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
 *   /sys/class/hwmon/hwmonN/fan1_input           (CPU fan RPM, read)
 *   /sys/class/hwmon/hwmonN/fan2_input           (GPU fan RPM, read)
 *   /sys/devices/platform/legionix-wmi-bridge/gpu_mode         (0/1/2 r/w)
 *   /sys/devices/platform/legionix-wmi-bridge/gpu_mode_status  (0/1 read)
 *   /sys/devices/platform/legionix-wmi-bridge/gpu_working_modes (runtime capability list)
 *   /sys/devices/platform/legionix-wmi-bridge/gpu_working_mode  (0..3 r/w)
 *   /sys/devices/platform/legionix-wmi-bridge/fan_curve        (10 r/w)
 *   /sys/devices/platform/legionix-wmi-bridge/fan_max_rpm      (RPM, read)
 *
 * Two WMI GUIDs are used:
 *   LENOVO_OTHER_METHOD  DC2A8805-…   methods 17 (Get) / 18 (Set)
 *     attr 0x04030001 CPU fan RPM
 *     attr 0x04030002 GPU fan RPM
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

static int legionix_wmi_get_fan_max_speed(u8 fan_id, u32 *rpm)
{
	u8 in_arg = fan_id;
	struct acpi_buffer input = { sizeof(in_arg), &in_arg };
	struct acpi_buffer output = { ACPI_ALLOCATE_BUFFER, NULL };
	union acpi_object *obj;
	acpi_status status;
	int ret = 0;

	status = wmi_evaluate_method(LEGIONIX_FAN_GUID, 0,
				     LEGIONIX_METHOD_FAN_GET_MAX_SPEED,
				     &input, &output);
	if (ACPI_FAILURE(status))
		return -EIO;

	obj = output.pointer;
	if (!obj)
		return -ENODATA;
	if (obj->type == ACPI_TYPE_INTEGER)
		*rpm = (u32)obj->integer.value;
	else if (obj->type == ACPI_TYPE_BUFFER && obj->buffer.length >= 4)
		*rpm = get_unaligned_le32(obj->buffer.pointer);
	else
		ret = -EPROTO;
	kfree(obj);
	return ret;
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
	return sysfs_emit(buf, dynamic_err ? "0 1 2\\n" : "0 1 2 3\\n");
}

static ssize_t gpu_working_mode_show(struct device *dev,
				     struct device_attribute *attr, char *buf)
{
	u32 mode;
	int err = legionix_get_gpu_working_mode(&mode);

	if (err)
		return err;
	return sysfs_emit(buf, "%u\\n", mode);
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
 * Firmware-declared max fan RPM — takes the larger of CPU (fan_id=1) and
 * GPU (fan_id=2) so consumers get "the ceiling this chassis physically
 * hits" without hardcoding per-model numbers. Callers use this to
 * normalise fan-progress bars / tray-icon gauges so the arc actually
 * saturates at the real hardware max, not a made-up 7000.
 */
static ssize_t fan_max_rpm_show(struct device *dev,
				struct device_attribute *attr, char *buf)
{
	u32 cpu = 0, gpu = 0;
	int err_cpu = legionix_wmi_get_fan_max_speed(1, &cpu);
	int err_gpu = legionix_wmi_get_fan_max_speed(2, &gpu);

	if (err_cpu && err_gpu)
		return err_cpu;
	/*
	 * Fan_Get_MaxSpeed on Legion AMD firmware (MACN 3x/4x series) returns
	 * RPM / 100 as a documented firmware convention — Legion Slim 5 CPU
	 * fan tops out at 6400 RPM and the method reports 64. Multiply
	 * unconditionally so the answer is deterministic across the whole
	 * Legion AMD family. If a future firmware breaks this convention
	 * (unlikely — all AMD Gen 8/9 units share it per LLL), gate the ×100
	 * on a firmware-family match rather than a runtime value threshold.
	 */
	cpu *= 100;
	gpu *= 100;
	/*
	 * Space-separated per fan_id: <fan1_max> <fan2_max>. fan_id ordering is
	 * firmware-defined (1=CPU, 2=GPU on every Legion AMD we've seen).
	 * Consumers normalise each fan reading against ITS OWN max — mixing
	 * the two behind a single scalar under-fills arcs when the lower-rated
	 * fan is the one at peak.
	 */
	return sysfs_emit(buf, "%u %u\n", cpu, gpu);
}

static DEVICE_ATTR_RW(gpu_mode);
static DEVICE_ATTR_RO(gpu_mode_status);
static DEVICE_ATTR_RO(gpu_working_modes);
static DEVICE_ATTR_RW(gpu_working_mode);
static DEVICE_ATTR_WO(deactivate_dgpu);
static DEVICE_ATTR_RW(fan_curve);
static DEVICE_ATTR_RO(fan_max_rpm);

static struct attribute *legionix_sysfs_attrs[] = {
	&dev_attr_gpu_mode.attr,
	&dev_attr_gpu_mode_status.attr,
	&dev_attr_gpu_working_modes.attr,
	&dev_attr_gpu_working_mode.attr,
	&dev_attr_deactivate_dgpu.attr,
	&dev_attr_fan_curve.attr,
	&dev_attr_fan_max_rpm.attr,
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
