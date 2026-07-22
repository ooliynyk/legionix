// SPDX-License-Identifier: GPL-2.0
/*
 * legionix-wmi-bridge — expose Lenovo Legion Gaming AMD fan RPM via
 * hwmon on kernels older than 7.2, without owning the WMI device.
 *
 * On kernels 6.15-7.1 the in-tree `lenovo-wmi-other` driver already
 * claims GUID DC2A8805-... but doesn't yet publish fan hwmon (that
 * came in v7.2 via Rong Zhang's series). We use the driver-less API
 * `wmi_evaluate_method(guid, ...)` which looks up the device by GUID
 * and invokes ACPI directly — coexisting with the claiming driver.
 *
 * Attribute-id layout (from mainline wmi-capdata.h, matches v7.2):
 *     [DEV:31..24][FEATURE:23..16][MODE:15..8][TYPE:7..0]
 * DEV=0x04 (fan), FEATURE=0x03 (RPM), MODE=0x00, TYPE=fan_id (1=CPU, 2=GPU)
 */

#include <linux/acpi.h>
#include <linux/hwmon.h>
#include <linux/module.h>
#include <linux/platform_device.h>
#include <linux/unaligned.h>
#include <linux/version.h>
#include <linux/wmi.h>

#define LEGIONIX_OTHER_GUID "DC2A8805-3A8C-41BA-A6F7-092E0089CD3B"
#define LEGIONIX_METHOD_GET_FEATURE_VALUE 17

#define LEGIONIX_ATTR_DEV_FAN     0x04u
#define LEGIONIX_ATTR_FEATURE_RPM 0x03u
#define LEGIONIX_ATTR_MODE_NONE   0x00u

static inline u32 legionix_attr_id(u8 dev, u8 feature, u8 mode, u8 type)
{
	return ((u32)dev << 24) | ((u32)feature << 16) | ((u32)mode << 8) | type;
}

struct legionix_method_args {
	u32 arg0;
	u32 arg1;
} __packed;

static int legionix_wmi_get_fan_rpm(u32 channel, u32 *rpm)
{
	struct legionix_method_args args = {
		.arg0 = legionix_attr_id(LEGIONIX_ATTR_DEV_FAN,
					 LEGIONIX_ATTR_FEATURE_RPM,
					 LEGIONIX_ATTR_MODE_NONE,
					 (u8)(channel + 1)),
		.arg1 = 0,
	};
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
	if (obj->type == ACPI_TYPE_INTEGER) {
		*rpm = (u32)obj->integer.value;
	} else if (obj->type == ACPI_TYPE_BUFFER && obj->buffer.length >= 4) {
		*rpm = get_unaligned_le32(obj->buffer.pointer);
	} else {
		ret = -EPROTO;
	}
	kfree(obj);
	return ret;
}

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

static struct platform_device *legionix_pdev;

static int __init legionix_init(void)
{
	struct device *hwmon;
	u32 rpm;
	int err;

	/*
	 * Kernel ≥ 7.2 ships native fan hwmon via lenovo-wmi-other, and
	 * both this bridge and the mainline driver would race to publish
	 * the same /sys/class/hwmon entries. Refuse to insert on those.
	 */
#if LINUX_VERSION_CODE >= KERNEL_VERSION(7, 2, 0)
	pr_info("legionix-wmi-bridge: kernel ≥ 7.2 has native fan hwmon, skipping\n");
	return -ENODEV;
#endif

	/*
	 * Refuse to install a dangling hwmon device if the firmware can't
	 * answer the fan-speed method — no target GUID / method mismatch /
	 * hardware from a different Legion generation.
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
		platform_device_unregister(legionix_pdev);
		return PTR_ERR(hwmon);
	}
	return 0;
}

static void __exit legionix_exit(void)
{
	if (legionix_pdev)
		platform_device_unregister(legionix_pdev);
}

module_init(legionix_init);
module_exit(legionix_exit);

MODULE_AUTHOR("Oleksandr Oliinyk");
MODULE_DESCRIPTION("Lenovo Legion WMI → hwmon fan RPM bridge (stopgap for kernels < 7.2)");
MODULE_LICENSE("GPL");
