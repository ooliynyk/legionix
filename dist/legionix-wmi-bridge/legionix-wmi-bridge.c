// SPDX-License-Identifier: GPL-2.0
/*
 * legionix-wmi-bridge — Lenovo Legion Gaming AMD WMI → sysfs bridge for
 * kernels where the in-tree `lenovo-wmi-other` driver
 * claims the WMI device but doesn't expose every WMI feature needed by
 * Legionix (fan hwmon, GPU working-mode
 * toggle, or fan-curve set. We use the driver-less `wmi_evaluate_method`
 * API so we coexist with the claiming driver.
 *
 * Exposed to userspace:
 *   /sys/class/hwmon/hwmonN/name = "legionix"
 *   /sys/class/hwmon/hwmonN/fan1_input           (fan channel 1 RPM, read)
 *   /sys/class/hwmon/hwmonN/fan2_input           (fan channel 2 RPM, read)
 *   /sys/devices/platform/legionix-wmi-bridge/gpu_mode         (0/1/2 r/w)
 *   /sys/devices/platform/legionix-wmi-bridge/gpu_mode_status  (0/1 read)
 *   /sys/devices/platform/legionix-wmi-bridge/gpu_working_modes (runtime capability list)
 *   /sys/devices/platform/legionix-wmi-bridge/gpu_working_mode  (0..3 r/w)
 *   /sys/devices/platform/legionix-wmi-bridge/fan_curve        (10 r/w)
 *   /sys/devices/platform/legionix-wmi-bridge/fan_max_rpm      (RPM, read)
 *
 * Two WMI GUIDs are used:
 *   LENOVO_OTHER_METHOD  DC2A8805-…   methods 17 (Get) / 18 (Set)
 *     attr 0x04030001 fan channel 1 RPM
 *     attr 0x04030002 fan channel 2 RPM
 *     attr 0x00010000 iGPU mode  (0=hybrid, 1=iGPU-only, 2=auto)
 *     attr 0x000F0000 iGPU mode change status (1=applied, 0=dGPU busy)
 *   LENOVO_FAN_METHOD    92549549-…   methods 5 (GetTable) / 6 (SetTable)
 *     10 fan levels (1..10) at offsets 6,8,10,12,14,16,18,20,22,24 in a
 *     32-byte buffer; temp thresholds are BIOS-hardcoded.
 */

#include <linux/acpi.h>
#include <linux/delay.h>
#include <linux/hwmon.h>
#include <linux/module.h>
#include <linux/mutex.h>
#include <linux/platform_device.h>
#include <linux/unaligned.h>
#include <linux/wmi.h>

#define LEGIONIX_OTHER_GUID "DC2A8805-3A8C-41BA-A6F7-092E0089CD3B"
#define LEGIONIX_FAN_GUID   "92549549-4BDE-4F06-AC04-CE8BF898DBAA"
#define LEGIONIX_FAN_TABLE_DATA_GUID "87FB2A6D-D802-48E7-9208-4576C5F5C8D8"

#define LEGIONIX_METHOD_GET_FEATURE_VALUE 17
#define LEGIONIX_METHOD_SET_FEATURE_VALUE 18
#define LEGIONIX_METHOD_FAN_GET_MAX_SPEED  3
#define LEGIONIX_METHOD_FAN_GET_TABLE      5
#define LEGIONIX_METHOD_FAN_SET_TABLE      6

#define LEGIONIX_ATTR_DEV_FAN     0x04u
#define LEGIONIX_ATTR_FEATURE_RPM 0x03u
#define LEGIONIX_ATTR_MODE_NONE   0x00u

/* Full attribute IDs — the "other" WMI method addresses features by 32-bit
 * IDs whose layout matches mainline v7.2 wmi-capdata.h:
 *     [DEV:31..24][FEATURE:23..16][MODE:15..8][TYPE:7..0]
 */
#define LEGIONIX_ATTR_GPU_MODE           0x00010000u
#define LEGIONIX_ATTR_GPU_MODE_STATUS    0x000F0000u
#define LEGIONIX_ATTR_DYNAMIC_DISPLAY    0x00040000u
#define LEGIONIX_ATTR_DGPU_NOTIFY        0x02070000u

#define LEGIONIX_GPU_WORKING_HYBRID      0u
#define LEGIONIX_GPU_WORKING_IGPU_ONLY   1u
#define LEGIONIX_GPU_WORKING_AUTO        2u
#define LEGIONIX_GPU_WORKING_DGPU_ONLY   3u

static inline u32 legionix_attr_id(u8 dev, u8 feature, u8 mode, u8 type)
{
	return ((u32)dev << 24) | ((u32)feature << 16) | ((u32)mode << 8) | type;
}

struct legionix_method_args {
	u32 arg0;
	u32 arg1;
} __packed;

static DEFINE_MUTEX(legionix_wmi_lock);

/*
 * Fan curve is a 32-byte buffer with 10 u8 levels packed at fixed offsets.
 * The remaining bytes are a header the firmware fills / ignores; upstream
 * LLL uses the same layout, so match theirs verbatim to stay compatible.
 */
#define LEGIONIX_FAN_CURVE_BUF_SIZE 0x20
#define LEGIONIX_FAN_CURVE_POINTS   10
#define LEGIONIX_FAN_CURVE_MIN_LEVEL 1
#define LEGIONIX_FAN_CURVE_MAX_LEVEL 10

static const size_t legionix_curve_offsets[LEGIONIX_FAN_CURVE_POINTS] = {
	6, 8, 10, 12, 14, 16, 18, 20, 22, 24,
};

/* ─── WMI helpers ────────────────────────────────────────────────────── */

static int legionix_wmi_get_feature(u32 attr_id, u32 *value)
{
	struct legionix_method_args args = { .arg0 = attr_id, .arg1 = 0 };
	struct acpi_buffer input = { sizeof(args), &args };
	struct acpi_buffer output = { ACPI_ALLOCATE_BUFFER, NULL };
	union acpi_object *obj;
	acpi_status status;
	int ret = 0;

	status = wmi_evaluate_method(LEGIONIX_OTHER_GUID, 0,
				     LEGIONIX_METHOD_GET_FEATURE_VALUE,
				     &input, &output);
	if (ACPI_FAILURE(status))
		return -EIO;

	obj = output.pointer;
	if (!obj)
		return -ENODATA;
	if (obj->type == ACPI_TYPE_INTEGER)
		*value = (u32)obj->integer.value;
	else if (obj->type == ACPI_TYPE_BUFFER && obj->buffer.length >= 4)
		*value = get_unaligned_le32(obj->buffer.pointer);
	else
		ret = -EPROTO;
	kfree(obj);
	return ret;
}

static int legionix_wmi_set_feature(u32 attr_id, u32 value)
{
	struct legionix_method_args args = { .arg0 = attr_id, .arg1 = value };
	struct acpi_buffer input = { sizeof(args), &args };
	/* Lenovo's documented SetFeature contract defines this 8-byte input but
	 * no portable output object. Do not invent integer-status semantics:
	 * transactional callers validate the known readable endpoints instead. */
	acpi_status status = wmi_evaluate_method(LEGIONIX_OTHER_GUID, 0,
						 LEGIONIX_METHOD_SET_FEATURE_VALUE,
						 &input, NULL);
	return ACPI_FAILURE(status) ? -EIO : 0;
}

static int legionix_wmi_get_fan_rpm(u32 channel, u32 *rpm)
{
	u32 attr = legionix_attr_id(LEGIONIX_ATTR_DEV_FAN,
				    LEGIONIX_ATTR_FEATURE_RPM,
				    LEGIONIX_ATTR_MODE_NONE,
				    (u8)(channel + 1));
	return legionix_wmi_get_feature(attr, rpm);
}

/* LENOVO_FAN_TABLE_DATA is a WMI data block, not a method. Its fixed record
 * header is mode/fan/sensor/reserved + FanTable_Data[10] + metadata +
 * SensorTable_Data[10]. The table gives actual firmware RPM ceilings and
 * temperature thresholds; unlike method 3 it works across the newer WMI ABI.
 */
#define LEGIONIX_FAN_TABLE_RECORD_SIZE 72u
#define LEGIONIX_FAN_TABLE_SPEED_COUNT_OFFSET 4u
#define LEGIONIX_FAN_TABLE_SPEEDS_OFFSET 8u
#define LEGIONIX_FAN_TABLE_SENSOR_COUNT_OFFSET 32u
#define LEGIONIX_FAN_TABLE_TEMPS_OFFSET 36u
#define LEGIONIX_FAN_TABLE_MAX_POINTS 10u

static int legionix_wmi_query_fan_table(u8 instance,
					union acpi_object **obj_out)
{
	struct acpi_buffer output = { ACPI_ALLOCATE_BUFFER, NULL };
	acpi_status status;

	status = wmi_query_block(LEGIONIX_FAN_TABLE_DATA_GUID, instance, &output);
	if (ACPI_FAILURE(status))
		return -EIO;
	if (!output.pointer)
		return -ENODATA;
	*obj_out = output.pointer;
	if ((*obj_out)->type != ACPI_TYPE_BUFFER) {
		kfree(*obj_out);
		return -EPROTO;
	}
	return 0;
}

static int legionix_wmi_get_fan_table_max_rpm(u32 *max_rpm)
{
	union acpi_object *obj;
	u8 *data;
	u32 offset, points, temps, i, rpm;
	int instances, instance, err;

	*max_rpm = 0;
	instances = wmi_instance_count(LEGIONIX_FAN_TABLE_DATA_GUID);
	if (instances <= 0)
		return instances ? instances : -ENODATA;
	for (instance = 0; instance < instances; instance++) {
		err = legionix_wmi_query_fan_table((u8)instance, &obj);
		if (err)
			return err;
		data = obj->buffer.pointer;
		if (!obj->buffer.length ||
		    obj->buffer.length % LEGIONIX_FAN_TABLE_RECORD_SIZE) {
			kfree(obj);
			return -EPROTO;
		}
		for (offset = 0;
		     offset + LEGIONIX_FAN_TABLE_RECORD_SIZE <= obj->buffer.length;
		     offset += LEGIONIX_FAN_TABLE_RECORD_SIZE) {
			points = get_unaligned_le32(data + offset +
				LEGIONIX_FAN_TABLE_SPEED_COUNT_OFFSET);
			temps = get_unaligned_le32(data + offset +
				LEGIONIX_FAN_TABLE_SENSOR_COUNT_OFFSET);
			if (!points || points > LEGIONIX_FAN_TABLE_MAX_POINTS ||
			    points != temps) {
				kfree(obj);
				return -EPROTO;
			}
			for (i = 0; i < points; i++) {
				rpm = get_unaligned_le16(data + offset +
					LEGIONIX_FAN_TABLE_SPEEDS_OFFSET + 2 * i);
				if (!rpm)
					continue;
				*max_rpm = max(*max_rpm, rpm);
			}
		}
		kfree(obj);
	}
	return *max_rpm ? 0 : -ENODATA;
}

static int legionix_wmi_set_fan_curve(const u8 levels[LEGIONIX_FAN_CURVE_POINTS])
{
	u8 buf[LEGIONIX_FAN_CURVE_BUF_SIZE] = { 0 };
	struct acpi_buffer input = { sizeof(buf), buf };
	acpi_status status;
	int i;

	for (i = 0; i < LEGIONIX_FAN_CURVE_POINTS; i++) {
		if (levels[i] < LEGIONIX_FAN_CURVE_MIN_LEVEL ||
		    levels[i] > LEGIONIX_FAN_CURVE_MAX_LEVEL)
			return -EINVAL;
		buf[legionix_curve_offsets[i]] = levels[i];
	}
	status = wmi_evaluate_method(LEGIONIX_FAN_GUID, 0,
				     LEGIONIX_METHOD_FAN_SET_TABLE,
				     &input, NULL);
	return ACPI_FAILURE(status) ? -EIO : 0;
}

static int legionix_wmi_get_fan_curve(u8 levels[LEGIONIX_FAN_CURVE_POINTS])
{
	/*
	 * Fan_Get_Table on LENOVO_FAN_METHOD takes a Sensor_ID + Fan_ID
	 * (u8, u8) — {0x03, 0x01} fetches the custom (Vantage-configured)
	 * curve for the CPU fan; sensor/fan are conflated at the firmware
	 * level so one query returns both fans' levels in the response.
	 */
	u8 in_args[2] = { 0x03, 0x01 };
	struct acpi_buffer input = { sizeof(in_args), in_args };
	struct acpi_buffer output = { ACPI_ALLOCATE_BUFFER, NULL };
	union acpi_object *obj;
	acpi_status status;
	int ret = 0;
	int i;

	status = wmi_evaluate_method(LEGIONIX_FAN_GUID, 0,
				     LEGIONIX_METHOD_FAN_GET_TABLE,
				     &input, &output);
	if (ACPI_FAILURE(status))
		return -EIO;

	obj = output.pointer;
	if (!obj) {
		return -ENODATA;
	}
	/*
	 * Response is `struct WMIFanTableRead { u32 FSFL; u32 FSS0..FSS9; u32 FSSA }`.
	 * The 10 level points sit at u32 offsets 1..10 → byte offsets 4,8,…,40.
	 * (Confusingly the SET buffer packs u8 levels at 6,8,10,… — separate
	 * layout that gets validated by the firmware.)
	 */
	if (obj->type == ACPI_TYPE_BUFFER && obj->buffer.length >= 44) {
		for (i = 0; i < LEGIONIX_FAN_CURVE_POINTS; i++) {
			u32 level = get_unaligned_le32(
				obj->buffer.pointer + 4 * (i + 1));

			if (level < LEGIONIX_FAN_CURVE_MIN_LEVEL ||
			    level > LEGIONIX_FAN_CURVE_MAX_LEVEL) {
				ret = -EPROTO;
				break;
			}
			levels[i] = (u8)level;
		}
	} else {
		ret = -EPROTO;
	}
	kfree(obj);
	return ret;
}

/* ─── hwmon (fan RPM) ────────────────────────────────────────────────── */

static umode_t legionix_hwmon_is_visible(const void *drvdata,
					 enum hwmon_sensor_types type, u32 attr,
					 int channel)
{
	if (type == hwmon_fan && attr == hwmon_fan_input)
		return 0444;
	return 0;
}

static int legionix_hwmon_read(struct device *dev,
			       enum hwmon_sensor_types type, u32 attr,
			       int channel, long *val)
{
	u32 rpm;
	int err;

	if (type != hwmon_fan || attr != hwmon_fan_input)
		return -EOPNOTSUPP;

	mutex_lock(&legionix_wmi_lock);
	err = legionix_wmi_get_fan_rpm((u32)channel, &rpm);
	mutex_unlock(&legionix_wmi_lock);
	if (err)
		return err;
	*val = rpm;
	return 0;
}

static const struct hwmon_ops legionix_hwmon_ops = {
	.is_visible = legionix_hwmon_is_visible,
	.read = legionix_hwmon_read,
};

static const struct hwmon_channel_info *const legionix_hwmon_info[] = {
	HWMON_CHANNEL_INFO(fan, HWMON_F_INPUT, HWMON_F_INPUT),
	NULL,
};

static const struct hwmon_chip_info legionix_hwmon_chip_info = {
	.ops = &legionix_hwmon_ops,
	.info = legionix_hwmon_info,
};

/* ─── sysfs on platform_device ──────────────────────────────────────── */

static ssize_t gpu_mode_show(struct device *dev, struct device_attribute *attr,
			     char *buf)
{
	u32 v;
	int err;

	mutex_lock(&legionix_wmi_lock);
	err = legionix_wmi_get_feature(LEGIONIX_ATTR_GPU_MODE, &v);
	mutex_unlock(&legionix_wmi_lock);
	if (err)
		return err;
	if (v > LEGIONIX_GPU_WORKING_AUTO)
		return -EPROTO;
	return sysfs_emit(buf, "%u\n", v);
}

static ssize_t gpu_mode_status_show(struct device *dev,
				    struct device_attribute *attr, char *buf)
{
	u32 v;
	int err;

	mutex_lock(&legionix_wmi_lock);
	err = legionix_wmi_get_feature(LEGIONIX_ATTR_GPU_MODE_STATUS, &v);
	mutex_unlock(&legionix_wmi_lock);
	if (err)
		return err;
	if (v > 1)
		return -EPROTO;
	return sysfs_emit(buf, "%u\n", v);
}

/*
 * Lenovo calls 0x00010000 "IGPU mode" and 0x00040000 "dynamic display
 * switching".  Together these two independently probed firmware features
 * form the user-visible GPU working modes.  There is deliberately no DMI
 * table here: a mode is shown only when its WMI endpoint answers on this
 * particular boot.  The four values are a stable Legion protocol contract:
 *   hybrid    = iGPU default + dynamic display off
 *   iGPU-only = iGPU-only     + dynamic display off
 *   auto      = iGPU auto     + dynamic display off
 *   dGPU-only = iGPU default + dynamic display on
 */
static int legionix_get_gpu_working_mode(u32 *mode)
{
	u32 igpu, dynamic;
	int err;

	err = legionix_wmi_get_feature(LEGIONIX_ATTR_GPU_MODE, &igpu);
	if (err)
		return err;
	if (igpu > LEGIONIX_GPU_WORKING_AUTO)
		return -EPROTO;

	err = legionix_wmi_get_feature(LEGIONIX_ATTR_DYNAMIC_DISPLAY, &dynamic);
	if (err)
		return err;
	if (dynamic > 1)
		return -EPROTO;
	if (igpu != LEGIONIX_GPU_WORKING_HYBRID && dynamic)
		return -EPROTO;
	if (igpu == LEGIONIX_GPU_WORKING_IGPU_ONLY ||
	    igpu == LEGIONIX_GPU_WORKING_AUTO) {
		*mode = igpu;
		return 0;
	}
	*mode = dynamic ? LEGIONIX_GPU_WORKING_DGPU_ONLY :
		LEGIONIX_GPU_WORKING_HYBRID;
	return 0;
}

struct legionix_gpu_raw_state {
	u32 igpu;
	u32 dynamic;
};

static int legionix_read_gpu_raw_state(struct legionix_gpu_raw_state *state)
{
	int err;

	err = legionix_wmi_get_feature(LEGIONIX_ATTR_GPU_MODE, &state->igpu);
	if (err)
		return err;
	if (state->igpu > LEGIONIX_GPU_WORKING_AUTO)
		return -EPROTO;
	err = legionix_wmi_get_feature(LEGIONIX_ATTR_DYNAMIC_DISPLAY,
				       &state->dynamic);
	if (err)
		return err;
	if (state->dynamic > 1)
		return -EPROTO;
	if (state->igpu != LEGIONIX_GPU_WORKING_HYBRID && state->dynamic)
		return -EPROTO;
	return 0;
}

static int legionix_restore_gpu_raw_state(
	const struct legionix_gpu_raw_state *state)
{
	struct legionix_gpu_raw_state observed;
	int err;

	if (!state->dynamic) {
		err = legionix_wmi_set_feature(LEGIONIX_ATTR_DYNAMIC_DISPLAY, 0);
		if (err)
			return err;
	}
	err = legionix_wmi_set_feature(LEGIONIX_ATTR_GPU_MODE, state->igpu);
	if (err)
		return err;
	if (state->dynamic) {
		err = legionix_wmi_set_feature(LEGIONIX_ATTR_DYNAMIC_DISPLAY, 1);
		if (err)
			return err;
	}
	err = legionix_read_gpu_raw_state(&observed);
	if (err)
		return err;
	if (observed.igpu != state->igpu ||
	    observed.dynamic != state->dynamic)
		return -EUCLEAN;
	return 0;
}

static int legionix_wait_gpu_target(u32 target)
{
	struct legionix_gpu_raw_state state;
	u32 wanted_igpu = target == LEGIONIX_GPU_WORKING_DGPU_ONLY ?
		LEGIONIX_GPU_WORKING_HYBRID : target;
	u32 wanted_dynamic = target == LEGIONIX_GPU_WORKING_DGPU_ONLY;
	int attempt, err;

	for (attempt = 0; attempt < 8; attempt++) {
		err = legionix_read_gpu_raw_state(&state);
		if (!err && state.igpu == wanted_igpu &&
		    state.dynamic == wanted_dynamic)
			return 0;
		if (attempt < 7)
			msleep(125);
	}
	return err ? err : -EUCLEAN;
}

static ssize_t gpu_working_modes_show(struct device *dev,
				      struct device_attribute *attr, char *buf)
{
	struct legionix_gpu_raw_state state;
	int err;

	mutex_lock(&legionix_wmi_lock);
	err = legionix_read_gpu_raw_state(&state);
	mutex_unlock(&legionix_wmi_lock);
	if (err)
		return err;
	return sysfs_emit(buf, "0 1 2 3\n");
}

static ssize_t gpu_working_mode_show(struct device *dev,
				     struct device_attribute *attr, char *buf)
{
	u32 mode;
	int err;

	mutex_lock(&legionix_wmi_lock);
	err = legionix_get_gpu_working_mode(&mode);
	mutex_unlock(&legionix_wmi_lock);
	if (err)
		return err;
	return sysfs_emit(buf, "%u\n", mode);
}

static ssize_t gpu_working_mode_store(struct device *dev,
				      struct device_attribute *attr,
				      const char *buf, size_t count)
{
	struct legionix_gpu_raw_state before;
	u32 target;
	bool mutated = false;
	int err, rollback_err;

	err = kstrtou32(buf, 10, &target);
	if (err)
		return err;
	if (target > LEGIONIX_GPU_WORKING_DGPU_ONLY)
		return -EINVAL;

	mutex_lock(&legionix_wmi_lock);
	err = legionix_read_gpu_raw_state(&before);
	if (err)
		goto out_unlock;
	/* Disable the dGPU-only display route before selecting an iGPU policy.
	 * This avoids a transient impossible combination on firmware that applies
	 * each WMI write eagerly. */
	if (target != LEGIONIX_GPU_WORKING_DGPU_ONLY) {
		mutated = true;
		err = legionix_wmi_set_feature(LEGIONIX_ATTR_DYNAMIC_DISPLAY, 0);
		if (err)
			goto rollback;
	}

	mutated = true;
	err = legionix_wmi_set_feature(LEGIONIX_ATTR_GPU_MODE,
		target == LEGIONIX_GPU_WORKING_DGPU_ONLY ?
		LEGIONIX_GPU_WORKING_HYBRID : target);
	if (err)
		goto rollback;
	if (target == LEGIONIX_GPU_WORKING_DGPU_ONLY) {
		err = legionix_wmi_set_feature(LEGIONIX_ATTR_DYNAMIC_DISPLAY, 1);
		if (err)
			goto rollback;
	}

	err = legionix_wait_gpu_target(target);
	if (err) {
		dev_warn(dev,
			 "GPU transition read-back pending or mismatched (%d); not rolling back a possibly queued firmware transition\n",
			 err);
		goto out_unlock;
	}
	mutex_unlock(&legionix_wmi_lock);
	return count;

rollback:
	if (mutated) {
		rollback_err = legionix_restore_gpu_raw_state(&before);
		if (rollback_err)
			dev_err(dev,
				"GPU transition failed (%d), rollback also failed (%d)\n",
				err, rollback_err);
		else
			dev_warn(dev,
				 "GPU transition failed (%d), prior state restored\n",
				 err);
	}
out_unlock:
	mutex_unlock(&legionix_wmi_lock);
	return err;
}

/*
 * Write-only trigger: echo 1 > deactivate_dgpu hints the firmware to power
 * down the discrete GPU if nothing is currently using it. Same WMI path
 * LenovoLegionToolkit uses for its "Deactivate discrete GPU" button. No
 * PCI-rescan / process-kill — purely a BIOS notification.
 */
static ssize_t deactivate_dgpu_store(struct device *dev,
				     struct device_attribute *attr,
				     const char *buf, size_t count)
{
	u32 v;
	int err = kstrtou32(buf, 10, &v);
	if (err)
		return err;
	if (v != 1)
		return -EINVAL;
	mutex_lock(&legionix_wmi_lock);
	err = legionix_wmi_set_feature(LEGIONIX_ATTR_DGPU_NOTIFY, 1);
	mutex_unlock(&legionix_wmi_lock);
	if (err)
		return err;
	return count;
}

static ssize_t fan_curve_show(struct device *dev,
			      struct device_attribute *attr, char *buf)
{
	u8 levels[LEGIONIX_FAN_CURVE_POINTS];
	int err;

	mutex_lock(&legionix_wmi_lock);
	err = legionix_wmi_get_fan_curve(levels);
	mutex_unlock(&legionix_wmi_lock);
	if (err)
		return err;
	return sysfs_emit(buf, "%u %u %u %u %u %u %u %u %u %u\n",
			  levels[0], levels[1], levels[2], levels[3], levels[4],
			  levels[5], levels[6], levels[7], levels[8], levels[9]);
}

static ssize_t fan_curve_store(struct device *dev,
			       struct device_attribute *attr, const char *buf,
			       size_t count)
{
	u8 levels[LEGIONIX_FAN_CURVE_POINTS];
	unsigned int tmp[LEGIONIX_FAN_CURVE_POINTS];
	int parsed = sscanf(buf, "%u %u %u %u %u %u %u %u %u %u",
			    &tmp[0], &tmp[1], &tmp[2], &tmp[3], &tmp[4],
			    &tmp[5], &tmp[6], &tmp[7], &tmp[8], &tmp[9]);
	u8 read_back[LEGIONIX_FAN_CURVE_POINTS];
	int i, attempt, err;

	if (parsed != LEGIONIX_FAN_CURVE_POINTS)
		return -EINVAL;
	for (i = 0; i < LEGIONIX_FAN_CURVE_POINTS; i++) {
		if (tmp[i] < LEGIONIX_FAN_CURVE_MIN_LEVEL ||
		    tmp[i] > LEGIONIX_FAN_CURVE_MAX_LEVEL)
			return -EINVAL;
		levels[i] = (u8)tmp[i];
	}
	mutex_lock(&legionix_wmi_lock);
	err = legionix_wmi_set_fan_curve(levels);
	if (err)
		goto out_unlock;
	for (attempt = 0; attempt < 8; attempt++) {
		err = legionix_wmi_get_fan_curve(read_back);
		if (!err && !memcmp(levels, read_back, sizeof(levels))) {
			mutex_unlock(&legionix_wmi_lock);
			return count;
		}
		if (attempt < 7)
			msleep(125);
	}
	if (!err)
		err = -EUCLEAN;
out_unlock:
	mutex_unlock(&legionix_wmi_lock);
	return err;
}

/*
 * Firmware-declared fan RPM ceiling from LENOVO_FAN_TABLE_DATA. No model
 * constants or synthetic fallback values are used.
 */
static ssize_t fan_max_rpm_show(struct device *dev,
				struct device_attribute *attr, char *buf)
{
	u32 max_rpm = 0;
	int err;

	mutex_lock(&legionix_wmi_lock);
	err = legionix_wmi_get_fan_table_max_rpm(&max_rpm);
	mutex_unlock(&legionix_wmi_lock);
	if (err)
		return err;
	if (!max_rpm)
		return -ENODATA;
	/* Fan_Id is a raw tuple key whose channel mapping differs by firmware
	 * generation. Expose one honest cross-record ceiling instead of falsely
	 * duplicating it as two per-channel values. */
	return sysfs_emit(buf, "%u\n", max_rpm);
}

/*
 * Read-only protocol inventory for LENOVO_FAN_TABLE_DATA. The WMI data block
 * is the authoritative source of per-fan current/default ceilings and the
 * temperature thresholds used by Vantage/LLT. Firmware layouts vary, so
 * expose the exact ACPI object first rather than guessing record offsets.
 * This is diagnostic-only and never evaluates a mutating WMI method.
 */
static ssize_t fan_table_data_raw_show(struct device *dev,
				       struct device_attribute *attr, char *buf)
{
	union acpi_object *obj;
	ssize_t at = 0;
	u32 i, limit;
	int instance, instances, err;

	instances = wmi_instance_count(LEGIONIX_FAN_TABLE_DATA_GUID);
	if (instances <= 0)
		return instances ? instances : -ENODATA;
	mutex_lock(&legionix_wmi_lock);
	for (instance = 0; instance < instances && at < PAGE_SIZE - 80;
	     instance++) {
		err = legionix_wmi_query_fan_table((u8)instance, &obj);
		if (err) {
			at = err;
			break;
		}
		at += sysfs_emit_at(buf, at,
				   "instance=%d type=buffer length=%u data=",
				   instance, obj->buffer.length);
		limit = min_t(u32, obj->buffer.length, 256);
		for (i = 0; i < limit && at < PAGE_SIZE - 4; i++)
			at += sysfs_emit_at(buf, at, "%02x",
					   obj->buffer.pointer[i]);
		at += sysfs_emit_at(buf, at, "\n");
		kfree(obj);
	}
	mutex_unlock(&legionix_wmi_lock);
	return at;
}

/* Decoded, machine-readable view of the same block. One line per firmware
 * record; consumers must use only records with matching point counts. */
static ssize_t fan_table_show(struct device *dev, struct device_attribute *attr,
			      char *buf)
{
	union acpi_object *obj;
	u8 *data;
	u32 offset, points, temps, i;
	ssize_t at = 0;
	int instance, instances, err;

	instances = wmi_instance_count(LEGIONIX_FAN_TABLE_DATA_GUID);
	if (instances <= 0)
		return instances ? instances : -ENODATA;
	mutex_lock(&legionix_wmi_lock);
	for (instance = 0; instance < instances && at < PAGE_SIZE - 128;
	     instance++) {
		err = legionix_wmi_query_fan_table((u8)instance, &obj);
		if (err) {
			at = err;
			break;
		}
		data = obj->buffer.pointer;
		if (!obj->buffer.length ||
		    obj->buffer.length % LEGIONIX_FAN_TABLE_RECORD_SIZE) {
			kfree(obj);
			at = -EPROTO;
			break;
		}
		for (offset = 0;
		     offset + LEGIONIX_FAN_TABLE_RECORD_SIZE <= obj->buffer.length;
		     offset += LEGIONIX_FAN_TABLE_RECORD_SIZE) {
			points = get_unaligned_le32(data + offset +
				LEGIONIX_FAN_TABLE_SPEED_COUNT_OFFSET);
			temps = get_unaligned_le32(data + offset +
				LEGIONIX_FAN_TABLE_SENSOR_COUNT_OFFSET);
			if (!points || points > LEGIONIX_FAN_TABLE_MAX_POINTS ||
			    points != temps) {
				at = -EPROTO;
				break;
			}
			at += sysfs_emit_at(buf, at,
				"instance=%d mode=%u fan_id=%u sensor_id=%u speeds=",
				instance, data[offset], data[offset + 1],
				data[offset + 2]);
			for (i = 0; i < points && at < PAGE_SIZE - 12; i++)
				at += sysfs_emit_at(buf, at, "%s%u", i ? "," : "",
					get_unaligned_le16(data + offset +
						LEGIONIX_FAN_TABLE_SPEEDS_OFFSET +
						2 * i));
			at += sysfs_emit_at(buf, at, " temps=");
			for (i = 0; i < points && at < PAGE_SIZE - 8; i++)
				at += sysfs_emit_at(buf, at, "%s%u", i ? "," : "",
					get_unaligned_le16(data + offset +
						LEGIONIX_FAN_TABLE_TEMPS_OFFSET +
						2 * i));
			at += sysfs_emit_at(buf, at, "\n");
		}
		kfree(obj);
		if (at < 0)
			break;
	}
	mutex_unlock(&legionix_wmi_lock);
	return at ? at : -ENODATA;
}

static DEVICE_ATTR_RO(gpu_mode);
static DEVICE_ATTR_RO(gpu_mode_status);
static DEVICE_ATTR_RO(gpu_working_modes);
static DEVICE_ATTR_RW(gpu_working_mode);
static DEVICE_ATTR_WO(deactivate_dgpu);
static DEVICE_ATTR_RW(fan_curve);
static DEVICE_ATTR_RO(fan_max_rpm);
static DEVICE_ATTR_RO(fan_table_data_raw);
static DEVICE_ATTR_RO(fan_table);

static struct attribute *legionix_sysfs_attrs[] = {
	&dev_attr_gpu_mode.attr,
	&dev_attr_gpu_mode_status.attr,
	&dev_attr_gpu_working_modes.attr,
	&dev_attr_gpu_working_mode.attr,
	&dev_attr_deactivate_dgpu.attr,
	&dev_attr_fan_curve.attr,
	&dev_attr_fan_max_rpm.attr,
	&dev_attr_fan_table_data_raw.attr,
	&dev_attr_fan_table.attr,
	NULL,
};

static const struct attribute_group legionix_sysfs_group = {
	.attrs = legionix_sysfs_attrs,
};

/* ─── module init/exit ──────────────────────────────────────────────── */

static struct platform_device *legionix_pdev;

static int __init legionix_init(void)
{
	struct device *hwmon;
	u32 rpm;
	int err;

	/*
	 * Firmware sanity-check on the RPM path before publishing anything —
	 * different Legion generation / wrong GUID → clean fail, no dangling
	 * sysfs.
	 */
	err = legionix_wmi_get_fan_rpm(0, &rpm);
	if (err) {
		pr_info("legionix-wmi-bridge: firmware fan-speed probe failed (%d)\n",
			err);
		return err;
	}

	legionix_pdev = platform_device_register_simple("legionix-wmi-bridge",
							PLATFORM_DEVID_NONE,
							NULL, 0);
	if (IS_ERR(legionix_pdev))
		return PTR_ERR(legionix_pdev);

	hwmon = devm_hwmon_device_register_with_info(&legionix_pdev->dev,
						     "legionix", NULL,
						     &legionix_hwmon_chip_info,
						     NULL);
	if (IS_ERR(hwmon)) {
		err = PTR_ERR(hwmon);
		goto err_unregister;
	}

	err = sysfs_create_group(&legionix_pdev->dev.kobj, &legionix_sysfs_group);
	if (err)
		goto err_unregister;

	return 0;

err_unregister:
	platform_device_unregister(legionix_pdev);
	return err;
}

static void __exit legionix_exit(void)
{
	if (legionix_pdev) {
		sysfs_remove_group(&legionix_pdev->dev.kobj, &legionix_sysfs_group);
		platform_device_unregister(legionix_pdev);
	}
}

module_init(legionix_init);
module_exit(legionix_exit);

MODULE_AUTHOR("Oleksandr Oliinyk");
MODULE_DESCRIPTION("Lenovo Legion WMI bridge: fan hwmon, GPU-mode toggle, fan curve (stopgap for kernels < 7.2)");
MODULE_LICENSE("GPL");
