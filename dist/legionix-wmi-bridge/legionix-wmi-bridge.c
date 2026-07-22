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
#include <linux/hwmon.h>
#include <linux/module.h>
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

static int legionix_wmi_query_fan_table(union acpi_object **obj_out)
{
	struct acpi_buffer output = { ACPI_ALLOCATE_BUFFER, NULL };
	acpi_status status;

	status = wmi_query_block(LEGIONIX_FAN_TABLE_DATA_GUID, 0, &output);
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
	u32 offset, points, i;
	int err;

	err = legionix_wmi_query_fan_table(&obj);
	if (err)
		return err;
	data = obj->buffer.pointer;
	*max_rpm = 0;
	for (offset = 0; offset + LEGIONIX_FAN_TABLE_RECORD_SIZE <= obj->buffer.length;
	     offset += LEGIONIX_FAN_TABLE_RECORD_SIZE) {
		points = get_unaligned_le32(data + offset + LEGIONIX_FAN_TABLE_SPEED_COUNT_OFFSET);
		if (!points || points > LEGIONIX_FAN_TABLE_MAX_POINTS)
			continue;
		for (i = 0; i < points; i++)
			*max_rpm = max_t(u32, *max_rpm,
				get_unaligned_le16(data + offset + LEGIONIX_FAN_TABLE_SPEEDS_OFFSET + 2 * i));
	}
	kfree(obj);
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
		for (i = 0; i < LEGIONIX_FAN_CURVE_POINTS; i++)
			levels[i] = (u8)get_unaligned_le32(
				obj->buffer.pointer + 4 * (i + 1));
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

	err = legionix_wmi_get_fan_rpm((u32)channel, &rpm);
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
	int err = legionix_wmi_get_feature(LEGIONIX_ATTR_GPU_MODE, &v);
	if (err)
		return err;
	return sysfs_emit(buf, "%u\n", v);
}

static ssize_t gpu_mode_store(struct device *dev, struct device_attribute *attr,
			      const char *buf, size_t count)
{
	u32 v;
	int err = kstrtou32(buf, 10, &v);
	if (err)
		return err;
	if (v > 2)
		return -EINVAL;
	err = legionix_wmi_set_feature(LEGIONIX_ATTR_GPU_MODE, v);
	if (err)
		return err;
	return count;
}

static ssize_t gpu_mode_status_show(struct device *dev,
				    struct device_attribute *attr, char *buf)
{
	u32 v;
	int err = legionix_wmi_get_feature(LEGIONIX_ATTR_GPU_MODE_STATUS, &v);
	if (err)
		return err;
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
	if (igpu == LEGIONIX_GPU_WORKING_IGPU_ONLY ||
	    igpu == LEGIONIX_GPU_WORKING_AUTO) {
		*mode = igpu;
		return 0;
	}
	if (igpu != LEGIONIX_GPU_WORKING_HYBRID)
		return -EPROTO;

	err = legionix_wmi_get_feature(LEGIONIX_ATTR_DYNAMIC_DISPLAY, &dynamic);
	if (err) {
		/* Old firmware without dynamic-display support still has Hybrid. */
		*mode = LEGIONIX_GPU_WORKING_HYBRID;
		return 0;
	}
	if (dynamic > 1)
		return -EPROTO;
	*mode = dynamic ? LEGIONIX_GPU_WORKING_DGPU_ONLY :
		LEGIONIX_GPU_WORKING_HYBRID;
	return 0;
}

static ssize_t gpu_working_modes_show(struct device *dev,
				      struct device_attribute *attr, char *buf)
{
	u32 value;
	int igpu_err, dynamic_err;

	igpu_err = legionix_wmi_get_feature(LEGIONIX_ATTR_GPU_MODE, &value);
	if (igpu_err)
		return igpu_err;
	dynamic_err = legionix_wmi_get_feature(LEGIONIX_ATTR_DYNAMIC_DISPLAY,
						      &value);
	return sysfs_emit(buf, dynamic_err ? "0 1 2\n" : "0 1 2 3\n");
}

static ssize_t gpu_working_mode_show(struct device *dev,
				     struct device_attribute *attr, char *buf)
{
	u32 mode;
	int err = legionix_get_gpu_working_mode(&mode);

	if (err)
		return err;
	return sysfs_emit(buf, "%u\n", mode);
}

static ssize_t gpu_working_mode_store(struct device *dev,
				      struct device_attribute *attr,
				      const char *buf, size_t count)
{
	u32 target, ignored;
	bool dynamic_supported;
	int err;

	err = kstrtou32(buf, 10, &target);
	if (err)
		return err;
	if (target > LEGIONIX_GPU_WORKING_DGPU_ONLY)
		return -EINVAL;

	/* A read probe is non-mutating and makes the capability decision per
	 * firmware, rather than by kernel version or laptop model. */
	dynamic_supported = !legionix_wmi_get_feature(LEGIONIX_ATTR_DYNAMIC_DISPLAY,
							       &ignored);
	if (target == LEGIONIX_GPU_WORKING_DGPU_ONLY && !dynamic_supported)
		return -EOPNOTSUPP;

	/* Disable the dGPU-only display route before selecting an iGPU policy.
	 * This avoids a transient impossible combination on firmware that applies
	 * each WMI write eagerly. */
	if (target != LEGIONIX_GPU_WORKING_DGPU_ONLY && dynamic_supported) {
		err = legionix_wmi_set_feature(LEGIONIX_ATTR_DYNAMIC_DISPLAY, 0);
		if (err)
			return err;
	}

	err = legionix_wmi_set_feature(LEGIONIX_ATTR_GPU_MODE,
		target == LEGIONIX_GPU_WORKING_DGPU_ONLY ?
		LEGIONIX_GPU_WORKING_HYBRID : target);
	if (err)
		return err;

	if (target == LEGIONIX_GPU_WORKING_DGPU_ONLY) {
		err = legionix_wmi_set_feature(LEGIONIX_ATTR_DYNAMIC_DISPLAY, 1);
		if (err)
			return err;
	}

	return count;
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
	err = legionix_wmi_set_feature(LEGIONIX_ATTR_DGPU_NOTIFY, 1);
	if (err)
		return err;
	return count;
}

static ssize_t fan_curve_show(struct device *dev,
			      struct device_attribute *attr, char *buf)
{
	u8 levels[LEGIONIX_FAN_CURVE_POINTS];
	int err = legionix_wmi_get_fan_curve(levels);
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
	int i, err;

	if (parsed != LEGIONIX_FAN_CURVE_POINTS)
		return -EINVAL;
	for (i = 0; i < LEGIONIX_FAN_CURVE_POINTS; i++) {
		if (tmp[i] < LEGIONIX_FAN_CURVE_MIN_LEVEL ||
		    tmp[i] > LEGIONIX_FAN_CURVE_MAX_LEVEL)
			return -EINVAL;
		levels[i] = (u8)tmp[i];
	}
	err = legionix_wmi_set_fan_curve(levels);
	if (err)
		return err;
	return count;
}

/*
 * Firmware-declared fan RPM ceiling from LENOVO_FAN_TABLE_DATA. No model
 * constants or synthetic fallback values are used.
 */
static ssize_t fan_max_rpm_show(struct device *dev,
				struct device_attribute *attr, char *buf)
{
	u32 max_rpm = 0;
	int err = legionix_wmi_get_fan_table_max_rpm(&max_rpm);

	if (err)
		return err;
	if (!max_rpm)
		return -ENODATA;
	/* Preserve the existing per-fan userspace shape. A table without separate
	 * fan records exposes one shared ceiling; report that fact consistently. */
	return sysfs_emit(buf, "%u %u\n", max_rpm, max_rpm);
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
	struct acpi_buffer output = { ACPI_ALLOCATE_BUFFER, NULL };
	union acpi_object *obj;
	acpi_status status;
	ssize_t at = 0;
	u32 i, limit;

	status = wmi_query_block(LEGIONIX_FAN_TABLE_DATA_GUID, 0, &output);
	if (ACPI_FAILURE(status))
		return -EIO;
	obj = output.pointer;
	if (!obj)
		return -ENODATA;

	if (obj->type == ACPI_TYPE_BUFFER) {
		at += sysfs_emit_at(buf, at, "type=buffer length=%u data=", obj->buffer.length);
		/* Keep within a sysfs page while retaining enough bytes to identify
		 * the record layout. */
		limit = min_t(u32, obj->buffer.length, 512);
		for (i = 0; i < limit && at < PAGE_SIZE - 4; i++)
			at += sysfs_emit_at(buf, at, "%02x", obj->buffer.pointer[i]);
		at += sysfs_emit_at(buf, at, "\n");
	} else {
		at = sysfs_emit(buf, "type=%u\n", obj->type);
	}

	kfree(obj);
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
	int err;

	err = legionix_wmi_query_fan_table(&obj);
	if (err)
		return err;
	data = obj->buffer.pointer;
	for (offset = 0; offset + LEGIONIX_FAN_TABLE_RECORD_SIZE <= obj->buffer.length;
	     offset += LEGIONIX_FAN_TABLE_RECORD_SIZE) {
		points = get_unaligned_le32(data + offset + LEGIONIX_FAN_TABLE_SPEED_COUNT_OFFSET);
		temps = get_unaligned_le32(data + offset + LEGIONIX_FAN_TABLE_SENSOR_COUNT_OFFSET);
		if (!points || points > LEGIONIX_FAN_TABLE_MAX_POINTS || points != temps)
			continue;
		at += sysfs_emit_at(buf, at, "mode=%u fan_id=%u sensor_id=%u speeds=",
			data[offset], data[offset + 1], data[offset + 2]);
		for (i = 0; i < points && at < PAGE_SIZE - 12; i++)
			at += sysfs_emit_at(buf, at, "%s%u", i ? "," : "",
				get_unaligned_le16(data + offset + LEGIONIX_FAN_TABLE_SPEEDS_OFFSET + 2 * i));
		at += sysfs_emit_at(buf, at, " temps=");
		for (i = 0; i < points && at < PAGE_SIZE - 8; i++)
			at += sysfs_emit_at(buf, at, "%s%u", i ? "," : "",
				get_unaligned_le16(data + offset + LEGIONIX_FAN_TABLE_TEMPS_OFFSET + 2 * i));
		at += sysfs_emit_at(buf, at, "\n");
	}
	kfree(obj);
	return at ? at : -ENODATA;
}

static DEVICE_ATTR_RW(gpu_mode);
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
