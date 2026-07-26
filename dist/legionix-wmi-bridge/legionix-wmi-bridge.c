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
 *   /sys/class/hwmon/hwmonN/fanN_input           (discovered fan RPM channels)
 *   /sys/devices/platform/legionix-wmi-bridge/gpu_mode         (0/1/2 read)
 *   /sys/devices/platform/legionix-wmi-bridge/gpu_mode_status  (0/1 read)
 *   /sys/devices/platform/legionix-wmi-bridge/gpu_working_modes (0..2 raw policy, +3 with dynamic route)
 *   /sys/devices/platform/legionix-wmi-bridge/gpu_working_mode  (capability-gated r/w transaction)
 *   /sys/devices/platform/legionix-wmi-bridge/bios_graphics_modes (0=Switchable, 1=Discrete)
 *   /sys/devices/platform/legionix-wmi-bridge/bios_graphics_mode  (exact DMI/BIOS/EFI-gated)
 *   /sys/devices/platform/legionix-wmi-bridge/fan_curve        (10 r/w)
 *   /sys/devices/platform/legionix-wmi-bridge/fan_max_rpm      (RPM, read)
 *
 * WMI endpoints are enabled independently from the firmware capability-data
 * blocks. A known read-only probe is used only as a compatibility fallback
 * when capability data itself is absent; mutating endpoints require declared
 * GET+SET support (except the separately validated legacy fan-table ABI).
 *
 * Relevant WMI GUIDs:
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
#include <linux/dmi.h>
#include <linux/efi.h>
#include <linux/hwmon.h>
#include <linux/module.h>
#include <linux/mutex.h>
#include <linux/platform_device.h>
#include <linux/slab.h>
#include <linux/unaligned.h>
#include <linux/version.h>
#include <linux/wmi.h>

#include "bios-graphics-transaction.h"
#include "gpu-mode-transaction.h"

#define LEGIONIX_OTHER_GUID "DC2A8805-3A8C-41BA-A6F7-092E0089CD3B"
#define LEGIONIX_GAMEZONE_GUID "887B54E3-DDDC-4B2C-8B88-68A26A8835D0"
#define LEGIONIX_FAN_GUID   "92549549-4BDE-4F06-AC04-CE8BF898DBAA"
#define LEGIONIX_FAN_TABLE_DATA_GUID "87FB2A6D-D802-48E7-9208-4576C5F5C8D8"
#define LEGIONIX_CAPDATA00_GUID "362A3AFE-3D96-4665-8530-96DAD5BB300E"
#define LEGIONIX_CAPDATA01_GUID "7A8F5407-CB67-4D6E-B547-39B3BE018154"

#define LEGIONIX_METHOD_GET_FEATURE_VALUE 17
#define LEGIONIX_METHOD_SET_FEATURE_VALUE 18
#define LEGIONIX_METHOD_FAN_GET_MAX_SPEED  3
#define LEGIONIX_METHOD_FAN_GET_TABLE      5
#define LEGIONIX_METHOD_FAN_SET_TABLE      6
#define LEGIONIX_METHOD_GAMEZONE_GSYNC_SUPPORT 40
#define LEGIONIX_METHOD_GAMEZONE_GSYNC_GET     41
#define LEGIONIX_METHOD_GAMEZONE_GSYNC_SET     42
#define LEGIONIX_METHOD_GAMEZONE_IGPU_SUPPORT  63
#define LEGIONIX_METHOD_GAMEZONE_IGPU_GET      64
#define LEGIONIX_METHOD_GAMEZONE_IGPU_SET      65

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
#define LEGIONIX_ATTR_CPU_TEMPERATURE    0x05040000u
#define LEGIONIX_ATTR_GPU_TEMPERATURE    0x05050000u
#define LEGIONIX_ATTR_CPU_FAN_RPM        0x04030001u
#define LEGIONIX_ATTR_GPU_FAN_RPM        0x04030002u

#define LEGIONIX_SUPPORT_VALID 0x01u
#define LEGIONIX_SUPPORT_GET   0x02u
#define LEGIONIX_SUPPORT_SET   0x04u
#define LEGIONIX_MAX_FANS      4u
#define LEGIONIX_MIN_TEMPERATURE_C 1u
#define LEGIONIX_MAX_TEMPERATURE_C 125u

#define LEGIONIX_GPU_WORKING_HYBRID      0u
#define LEGIONIX_GPU_WORKING_IGPU_ONLY   1u
#define LEGIONIX_GPU_WORKING_AUTO        2u
#define LEGIONIX_GPU_WORKING_DGPU_ONLY   3u

#define LEGIONIX_BIOS_SETUP_SIZE 0x2bcu
#define LEGIONIX_BIOS_GRAPHICS_OFFSET 0x258u
#define LEGIONIX_BIOS_SETUP_ATTRIBUTES \
	(EFI_VARIABLE_NON_VOLATILE | EFI_VARIABLE_BOOTSERVICE_ACCESS | \
	 EFI_VARIABLE_RUNTIME_ACCESS)

static bool experimental_bios_graphics_write;
module_param_named(experimental_bios_graphics_write,
		   experimental_bios_graphics_write, bool, 0400);
MODULE_PARM_DESC(experimental_bios_graphics_write,
		 "Enable experimental exact-image writes to the audited BIOS Graphics Device Setup variable");

static inline u32 legionix_attr_id(u8 dev, u8 feature, u8 mode, u8 type)
{
	return ((u32)dev << 24) | ((u32)feature << 16) | ((u32)mode << 8) | type;
}

struct legionix_method_args {
	u32 arg0;
	u32 arg1;
} __packed;

static DEFINE_MUTEX(legionix_wmi_lock);

struct legionix_capdata00 {
	u32 id;
	u32 supported;
	u32 default_value;
} __packed;

struct legionix_capdata01 {
	struct legionix_capdata00 base;
	u32 step;
	u32 min_value;
	u32 max_value;
} __packed;

struct legionix_capabilities {
	int other_instance;
	int gamezone_instance;
	int fan_method_instance;
	bool capdata00_present;
	bool capdata00_complete;
	bool capdata01_present;
	bool capdata01_complete;
	bool profile_tunables;
	u8 fan_mask;
	u8 fan_identity_mask;
	bool gpu_mode_get;
	bool gpu_mode_set;
	bool gpu_status_get;
	bool dynamic_display_get;
	bool dynamic_display_set;
	bool dynamic_display_unsupported;
	u32 gamezone_gsync_support;
	bool gamezone_gsync_probe_readable;
	u32 gamezone_gsync_probe_status;
	bool gamezone_gsync_get;
	bool gamezone_gsync_set;
	u32 gamezone_igpu_support;
	bool gamezone_igpu_get;
	bool gamezone_igpu_set;
	bool gpu_policy_conflict;
	bool bios_graphics_route_conflict;
	bool gpu_write_lockout;
	enum legionix_gpu_route gpu_route;
	bool dgpu_notify_set;
	bool cpu_temperature_get;
	bool gpu_temperature_get;
	bool fan_curve_get;
	bool fan_curve_set;
	bool fan_table_data;
};

static struct legionix_capabilities legionix_caps = {
	.other_instance = -1,
	.gamezone_instance = -1,
	.fan_method_instance = -1,
};

struct legionix_bios_graphics_capabilities {
	bool dmi_bios_match;
	bool readable;
	bool firmware_writable;
	bool write_enabled;
	bool write_lockout;
};

static struct legionix_bios_graphics_capabilities legionix_bios_graphics_caps;

#if IS_ENABLED(CONFIG_EFI)
static efi_char16_t legionix_bios_setup_name[] = {
	'S', 'e', 't', 'u', 'p', 0
};

static efi_guid_t legionix_bios_setup_guid =
	EFI_GUID(0xa04a27f4, 0xdf00, 0x4d42,
		 0xb5, 0x52, 0x39, 0x51, 0x13, 0x02, 0x11, 0x3d);
#endif

static const struct dmi_system_id legionix_bios_graphics_dmi_table[] = {
	{
		.ident = "Lenovo Legion Slim 5 14APH8 82Y5 MACN38WW",
		.matches = {
			DMI_EXACT_MATCH(DMI_SYS_VENDOR, "LENOVO"),
			DMI_EXACT_MATCH(DMI_PRODUCT_NAME, "82Y5"),
			DMI_EXACT_MATCH(DMI_PRODUCT_VERSION,
					"Legion Slim 5 14APH8"),
			DMI_EXACT_MATCH(DMI_BIOS_VERSION, "MACN38WW"),
		},
	},
	{ }
};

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

static int legionix_wmi_query_buffer(const char *guid, u8 instance,
				     size_t minimum_size,
				     union acpi_object **obj_out)
{
	struct acpi_buffer output = { ACPI_ALLOCATE_BUFFER, NULL };
	union acpi_object *obj;
	acpi_status status;

	status = wmi_query_block(guid, instance, &output);
	if (ACPI_FAILURE(status))
		return -EIO;
	obj = output.pointer;
	if (!obj)
		return -ENODATA;
	if (obj->type != ACPI_TYPE_BUFFER ||
	    obj->buffer.length < minimum_size) {
		kfree(obj);
		return -EPROTO;
	}
	*obj_out = obj;
	return 0;
}

static int legionix_wmi_get_capdata00(u8 instance,
				      struct legionix_capdata00 *record)
{
	union acpi_object *obj;
	int err;

	err = legionix_wmi_query_buffer(LEGIONIX_CAPDATA00_GUID, instance,
					sizeof(*record), &obj);
	if (err)
		return err;
	record->id = get_unaligned_le32(obj->buffer.pointer);
	record->supported = get_unaligned_le32(obj->buffer.pointer + 4);
	record->default_value = get_unaligned_le32(obj->buffer.pointer + 8);
	kfree(obj);
	return 0;
}

static int legionix_wmi_get_capdata01(u8 instance,
				      struct legionix_capdata01 *record)
{
	union acpi_object *obj;
	int err;

	err = legionix_wmi_query_buffer(LEGIONIX_CAPDATA01_GUID, instance,
					sizeof(*record), &obj);
	if (err)
		return err;
	record->base.id = get_unaligned_le32(obj->buffer.pointer);
	record->base.supported = get_unaligned_le32(obj->buffer.pointer + 4);
	record->base.default_value = get_unaligned_le32(obj->buffer.pointer + 8);
	record->step = get_unaligned_le32(obj->buffer.pointer + 12);
	record->min_value = get_unaligned_le32(obj->buffer.pointer + 16);
	record->max_value = get_unaligned_le32(obj->buffer.pointer + 20);
	kfree(obj);
	return 0;
}

static u32 legionix_wmi_capdata00_support(u32 attr_id)
{
	struct legionix_capdata00 record;
	u32 support = 0;
	int count, instance;
	bool matched = false;

	count = wmi_instance_count(LEGIONIX_CAPDATA00_GUID);
	if (count <= 0 || count > U8_MAX + 1)
		return 0;
	for (instance = 0; instance < count; instance++) {
		if (legionix_wmi_get_capdata00((u8)instance, &record) ||
		    record.id != attr_id)
			continue;
		/* Duplicate exact IDs make the inventory ambiguous. All callers
		 * fail closed instead of accepting whichever record came first. */
		if (matched)
			return 0;
		matched = true;
		support = record.supported;
	}
	return matched ? support : 0;
}

static bool legionix_supports(u32 support, u32 required)
{
	return (support & (LEGIONIX_SUPPORT_VALID | required)) ==
		(LEGIONIX_SUPPORT_VALID | required);
}

static bool legionix_profile_tunable_id(u32 attr_id)
{
	switch (attr_id & 0xffff00ffu) {
	case 0x01010000u: /* ppt_pl2_sppt */
	case 0x01020000u: /* ppt_pl1_spl */
	case 0x01030000u: /* ppt_pl3_fppt */
	case 0x01040000u: /* cpu_temp */
	case 0x01060000u: /* ppt_cpu_cl */
	case 0x02010000u: /* gpu_nv_ppab */
	case 0x02020000u: /* gpu_nv_ctgp */
	case 0x02030000u: /* gpu_temp */
	case 0x02040000u: /* gpu_nv_ac_offset */
		return true;
	default:
		return false;
	}
}

static bool legionix_standard_profile_mode(u32 attr_id)
{
	u8 mode = (attr_id >> 8) & 0xff;

	return mode == 0x01 || mode == 0x02 || mode == 0x03 ||
	       mode == 0xe0;
}

static bool legionix_capdata01_shape_valid(
	const struct legionix_capdata01 *record)
{
	return record->step &&
	       record->min_value <= record->base.default_value &&
	       record->base.default_value <= record->max_value &&
	       !((record->base.default_value - record->min_value) %
		 record->step);
}

static int legionix_wmi_find_capdata01(
	u32 attr_id, struct legionix_capdata01 *found)
{
	struct legionix_capdata01 record;
	bool matched = false;
	int count, instance, err;

	count = wmi_instance_count(LEGIONIX_CAPDATA01_GUID);
	if (count <= 0 || count > U8_MAX + 1)
		return count < 0 ? count : -ENODATA;
	for (instance = 0; instance < count; instance++) {
		err = legionix_wmi_get_capdata01((u8)instance, &record);
		if (err)
			return err;
		if (record.base.id != attr_id)
			continue;
		if (matched)
			return -EPROTO;
		*found = record;
		matched = true;
	}
	return matched ? 0 : -ENOENT;
}

static bool legionix_profile_tunable_record(
	const struct legionix_capdata01 *record)
{
	return legionix_profile_tunable_id(record->base.id) &&
	       legionix_standard_profile_mode(record->base.id) &&
	       legionix_capdata01_shape_valid(record) &&
	       legionix_supports(record->base.supported,
			LEGIONIX_SUPPORT_GET | LEGIONIX_SUPPORT_SET);
}

/*
 * A policy provider is writable only through complete OtherMethod CapData or
 * the exact GameZone 63/64/65 support/get/set family. Display-route discovery
 * remains independent; failed/partial OtherMethod CapData is UNKNOWN.
 */
static bool legionix_other_gpu_policy_rw(void)
{
	return legionix_caps.capdata00_complete &&
	       legionix_caps.gpu_mode_get &&
	       legionix_caps.gpu_mode_set;
}

static bool legionix_gamezone_gpu_policy_rw(void)
{
	return legionix_caps.gamezone_igpu_get &&
	       legionix_caps.gamezone_igpu_set;
}

static bool legionix_gpu_policy_rw(void)
{
	return !legionix_caps.gpu_policy_conflict &&
	       (legionix_other_gpu_policy_rw() ||
		legionix_gamezone_gpu_policy_rw());
}

static bool legionix_gpu_raw_policy_rw(void)
{
	return legionix_gpu_policy_rw() &&
	       legionix_caps.gpu_route == LEGIONIX_GPU_ROUTE_RAW;
}

static bool legionix_gpu_combined_rw(void)
{
	return legionix_gpu_policy_rw() &&
	       (legionix_caps.gpu_route == LEGIONIX_GPU_ROUTE_OTHER ||
		legionix_caps.gpu_route == LEGIONIX_GPU_ROUTE_GAMEZONE);
}

static int legionix_wmi_evaluate_u32(const char *guid, u8 instance,
				      u32 method,
				      const struct acpi_buffer *input,
				      u32 *value)
{
	struct acpi_buffer output = { ACPI_ALLOCATE_BUFFER, NULL };
	struct acpi_buffer empty_input = { 0, NULL };
	union acpi_object *obj;
	acpi_status status;
	int ret = 0;

	/*
	 * The WMI-ACPI method dispatcher requires an input descriptor even
	 * for methods without parameters. Passing a NULL descriptor makes
	 * GameZone's otherwise valid no-argument methods fail before AML is
	 * evaluated. This matches the in-tree Lenovo WMI helper and LLT's
	 * empty parameter collection.
	 */
	status = wmi_evaluate_method(guid, instance, method,
				     input ? input : &empty_input, &output);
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

static int legionix_wmi_get_feature(u32 attr_id, u32 *value)
{
	struct legionix_method_args args = { .arg0 = attr_id, .arg1 = 0 };
	struct acpi_buffer input = { sizeof(args), &args };

	if (legionix_caps.other_instance < 0)
		return -ENODEV;
	return legionix_wmi_evaluate_u32(LEGIONIX_OTHER_GUID,
		(u8)legionix_caps.other_instance,
		LEGIONIX_METHOD_GET_FEATURE_VALUE, &input, value);
}

static int legionix_wmi_set_feature(u32 attr_id, u32 value)
{
	struct legionix_method_args args = { .arg0 = attr_id, .arg1 = value };
	struct acpi_buffer input = { sizeof(args), &args };
	/* Lenovo's documented SetFeature contract defines this 8-byte input but
	 * no portable output object. Do not invent integer-status semantics:
	 * transactional callers validate the known readable endpoints instead. */
	acpi_status status;

	if (legionix_caps.other_instance < 0)
		return -ENODEV;
	status = wmi_evaluate_method(LEGIONIX_OTHER_GUID,
						 legionix_caps.other_instance,
						 LEGIONIX_METHOD_SET_FEATURE_VALUE,
						 &input, NULL);
	return ACPI_FAILURE(status) ? -EIO : 0;
}

static int legionix_wmi_gamezone_gsync_support(u32 *support)
{
	if (legionix_caps.gamezone_instance < 0)
		return -ENODEV;
	return legionix_wmi_evaluate_u32(LEGIONIX_GAMEZONE_GUID,
		(u8)legionix_caps.gamezone_instance,
		LEGIONIX_METHOD_GAMEZONE_GSYNC_SUPPORT, NULL, support);
}

static int legionix_wmi_gamezone_get_gsync(u32 *value)
{
	int err;

	if (legionix_caps.gamezone_instance < 0)
		return -ENODEV;
	err = legionix_wmi_evaluate_u32(LEGIONIX_GAMEZONE_GUID,
		(u8)legionix_caps.gamezone_instance,
		LEGIONIX_METHOD_GAMEZONE_GSYNC_GET, NULL, value);
	if (err)
		return err;
	return *value <= 1 ? 0 : -EPROTO;
}

static int legionix_wmi_gamezone_set_gsync(u8 value)
{
	struct acpi_buffer input = { sizeof(value), &value };
	acpi_status status;

	if (value > 1)
		return -EINVAL;
	if (legionix_caps.gamezone_instance < 0)
		return -ENODEV;
	/*
	 * Windows' MOF surface exposes an integer Data property, but the raw
	 * ACPI WMI transport contract is one u8 buffer. LenovoLegionLinux
	 * documents and sends that exact shape, and MACN38WW AML converts
	 * Arg2 with ToInteger(). A four-byte Linux buffer returned success
	 * without changing method-41 state on this firmware.
	 */
	static_assert(sizeof(value) == 1);
	status = wmi_evaluate_method(LEGIONIX_GAMEZONE_GUID,
		(u8)legionix_caps.gamezone_instance,
		LEGIONIX_METHOD_GAMEZONE_GSYNC_SET, &input, NULL);
	return ACPI_FAILURE(status) ? -EIO : 0;
}

static int legionix_wmi_gamezone_igpu_support(u32 *support)
{
	if (legionix_caps.gamezone_instance < 0)
		return -ENODEV;
	return legionix_wmi_evaluate_u32(LEGIONIX_GAMEZONE_GUID,
		(u8)legionix_caps.gamezone_instance,
		LEGIONIX_METHOD_GAMEZONE_IGPU_SUPPORT, NULL, support);
}

static int legionix_wmi_gamezone_get_igpu(u32 *value)
{
	int err;

	if (legionix_caps.gamezone_instance < 0)
		return -ENODEV;
	err = legionix_wmi_evaluate_u32(LEGIONIX_GAMEZONE_GUID,
					(u8)legionix_caps.gamezone_instance,
					LEGIONIX_METHOD_GAMEZONE_IGPU_GET,
					NULL, value);
	if (err)
		return err;
	return *value <= LEGIONIX_GPU_WORKING_AUTO ? 0 : -EPROTO;
}

static int legionix_wmi_gamezone_set_igpu(u32 value)
{
	struct acpi_buffer input = { sizeof(value), &value };
	u32 result;

	if (value > LEGIONIX_GPU_WORKING_AUTO)
		return -EINVAL;
	if (legionix_caps.gamezone_instance < 0)
		return -ENODEV;
	/*
	 * LenovoGameZoneData method 65 takes one uint32 `mode` and returns a
	 * uint32 result. Lenovo Legion Toolkit does not assign portable
	 * semantics to that result; exact method-64 read-back is authoritative.
	 */
	static_assert(sizeof(value) == 4);
	return legionix_wmi_evaluate_u32(LEGIONIX_GAMEZONE_GUID,
		(u8)legionix_caps.gamezone_instance,
		LEGIONIX_METHOD_GAMEZONE_IGPU_SET, &input, &result);
}

static int legionix_wmi_get_gpu_policy(u32 *value)
{
	u32 other;
	int err;

	if (legionix_caps.gpu_policy_conflict)
		return -EPROTO;
	if (legionix_caps.gamezone_igpu_get) {
		err = legionix_wmi_gamezone_get_igpu(value);
		if (err)
			return err;
		/*
		 * When both complete providers claim the same policy, keep
		 * checking that they agree. A split view must never be mutated.
		 */
		if (legionix_other_gpu_policy_rw()) {
			err = legionix_wmi_get_feature(LEGIONIX_ATTR_GPU_MODE,
						       &other);
			if (err)
				return err;
			if (other > LEGIONIX_GPU_WORKING_AUTO ||
			    other != *value) {
				pr_warn_ratelimited("legionix-wmi-bridge: GPU policy conflict: Other=%u GameZone=%u; refusing working-mode access\n",
						    other, *value);
				return -EPROTO;
			}
		}
		return 0;
	}
	if (!legionix_other_gpu_policy_rw())
		return -EOPNOTSUPP;
	err = legionix_wmi_get_feature(LEGIONIX_ATTR_GPU_MODE, value);
	if (err)
		return err;
	return *value <= LEGIONIX_GPU_WORKING_AUTO ? 0 : -EPROTO;
}

static int legionix_wmi_set_gpu_policy(u32 value)
{
	if (!legionix_gpu_policy_rw())
		return -EOPNOTSUPP;
	if (value > LEGIONIX_GPU_WORKING_AUTO)
		return -EINVAL;
	/* Match LLT: prefer the coherent GameZone 63/64/65 family. */
	if (legionix_gamezone_gpu_policy_rw())
		return legionix_wmi_gamezone_set_igpu(value);
	return legionix_wmi_set_feature(LEGIONIX_ATTR_GPU_MODE, value);
}

static int legionix_wmi_get_fan_rpm(u32 channel, u32 *rpm)
{
	u32 attr;

	if (channel >= LEGIONIX_MAX_FANS)
		return -EOPNOTSUPP;
	attr = legionix_attr_id(LEGIONIX_ATTR_DEV_FAN,
				    LEGIONIX_ATTR_FEATURE_RPM,
				    LEGIONIX_ATTR_MODE_NONE,
				    (u8)(channel + 1));
	return legionix_wmi_get_feature(attr, rpm);
}

static int legionix_wmi_get_temperature(u32 attr_id, u32 *temperature)
{
	int err;

	err = legionix_wmi_get_feature(attr_id, temperature);
	if (err)
		return err;
	if (*temperature < LEGIONIX_MIN_TEMPERATURE_C ||
	    *temperature > LEGIONIX_MAX_TEMPERATURE_C)
		return -EPROTO;
	return 0;
}

/* LENOVO_FAN_TABLE_DATA is a WMI data block, not a method. Its fixed record
 * layout is Mode(u16), Fan_Id(u16), FanTableSize(u32),
 * FanTable_Data(u16[10]), Sensor_ID(u32), SensorTableSize(u32),
 * SensorTable_Data(u16[10]), followed by 16 bytes of metadata that remain
 * raw until each WMI property offset is independently validated.
 * The table gives actual firmware RPM ceilings and temperature thresholds;
 * unlike method 3 it works across the newer WMI ABI.
 */
#define LEGIONIX_FAN_TABLE_RECORD_SIZE 72u
#define LEGIONIX_FAN_TABLE_MODE_OFFSET 0u
#define LEGIONIX_FAN_TABLE_FAN_ID_OFFSET 2u
#define LEGIONIX_FAN_TABLE_SPEED_COUNT_OFFSET 4u
#define LEGIONIX_FAN_TABLE_SPEEDS_OFFSET 8u
#define LEGIONIX_FAN_TABLE_SENSOR_ID_OFFSET 28u
#define LEGIONIX_FAN_TABLE_SENSOR_COUNT_OFFSET 32u
#define LEGIONIX_FAN_TABLE_TEMPS_OFFSET 36u
#define LEGIONIX_FAN_TABLE_MAX_POINTS 10u

static int legionix_wmi_query_fan_table(u8 instance,
					union acpi_object **obj_out)
{
	return legionix_wmi_query_buffer(LEGIONIX_FAN_TABLE_DATA_GUID,
					 instance, 1, obj_out);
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
		if (i && levels[i] < levels[i - 1])
			return -EINVAL;
		buf[legionix_curve_offsets[i]] = levels[i];
	}
	if (legionix_caps.fan_method_instance < 0)
		return -ENODEV;
	status = wmi_evaluate_method(LEGIONIX_FAN_GUID,
				     legionix_caps.fan_method_instance,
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

	if (legionix_caps.fan_method_instance < 0)
		return -ENODEV;
	status = wmi_evaluate_method(LEGIONIX_FAN_GUID,
				     legionix_caps.fan_method_instance,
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

/* ─── hwmon (fan RPM and firmware-controller temperatures) ──────────── */

static umode_t legionix_hwmon_is_visible(const void *drvdata,
					 enum hwmon_sensor_types type, u32 attr,
					 int channel)
{
	if (type == hwmon_fan &&
	    (attr == hwmon_fan_input || attr == hwmon_fan_label) &&
	    channel >= 0 && channel < LEGIONIX_MAX_FANS &&
	    (legionix_caps.fan_mask & BIT(channel)))
		return 0444;
	if (type == hwmon_temp &&
	    (attr == hwmon_temp_input || attr == hwmon_temp_label) &&
	    ((channel == 0 && legionix_caps.cpu_temperature_get) ||
	     (channel == 1 && legionix_caps.gpu_temperature_get)))
		return 0444;
	return 0;
}

static int legionix_hwmon_read(struct device *dev,
			       enum hwmon_sensor_types type, u32 attr,
			       int channel, long *val)
{
	u32 value;
	int err;

	mutex_lock(&legionix_wmi_lock);
	if (type == hwmon_fan && attr == hwmon_fan_input)
		err = legionix_wmi_get_fan_rpm((u32)channel, &value);
	else if (type == hwmon_temp && attr == hwmon_temp_input &&
		 channel == 0)
		err = legionix_wmi_get_temperature(
			LEGIONIX_ATTR_CPU_TEMPERATURE, &value);
	else if (type == hwmon_temp && attr == hwmon_temp_input &&
		 channel == 1)
		err = legionix_wmi_get_temperature(
			LEGIONIX_ATTR_GPU_TEMPERATURE, &value);
	else
		err = -EOPNOTSUPP;
	mutex_unlock(&legionix_wmi_lock);
	if (err)
		return err;
	*val = type == hwmon_temp ? (long)value * 1000 : value;
	return 0;
}

static int legionix_hwmon_read_string(struct device *dev,
				      enum hwmon_sensor_types type, u32 attr,
				      int channel, const char **str)
{
	static const char * const firmware_fan_labels[LEGIONIX_MAX_FANS] = {
		"Firmware fan 0x04030001",
		"Firmware fan 0x04030002",
		"Firmware fan 0x04030003",
		"Firmware fan 0x04030004",
	};

	if (type == hwmon_fan && attr == hwmon_fan_label &&
	    channel >= 0 && channel < LEGIONIX_MAX_FANS &&
	    (legionix_caps.fan_mask & BIT(channel))) {
		/* CPU/GPU are V3 capability semantics, not channel guesses. Only
		 * a complete, unique VALID+GET CapData record may assign them. */
		if (channel == 0 &&
		    (legionix_caps.fan_identity_mask & BIT(channel)))
			*str = "CPU";
		else if (channel == 1 &&
			 (legionix_caps.fan_identity_mask & BIT(channel)))
			*str = "GPU";
		else
			*str = firmware_fan_labels[channel];
		return 0;
	}
	if (type != hwmon_temp || attr != hwmon_temp_label)
		return -EOPNOTSUPP;
	if (channel == 0 && legionix_caps.cpu_temperature_get)
		*str = "CPU";
	else if (channel == 1 && legionix_caps.gpu_temperature_get)
		*str = "GPU";
	else
		return -EOPNOTSUPP;
	return 0;
}

static const struct hwmon_ops legionix_hwmon_ops = {
	.is_visible = legionix_hwmon_is_visible,
	.read = legionix_hwmon_read,
	.read_string = legionix_hwmon_read_string,
};

static const struct hwmon_channel_info *const legionix_hwmon_info[] = {
	HWMON_CHANNEL_INFO(fan, HWMON_F_INPUT | HWMON_F_LABEL,
			  HWMON_F_INPUT | HWMON_F_LABEL,
			  HWMON_F_INPUT | HWMON_F_LABEL,
			  HWMON_F_INPUT | HWMON_F_LABEL),
	HWMON_CHANNEL_INFO(temp, HWMON_T_INPUT | HWMON_T_LABEL,
			  HWMON_T_INPUT | HWMON_T_LABEL),
	NULL,
};

static const struct hwmon_chip_info legionix_hwmon_chip_info = {
	.ops = &legionix_hwmon_ops,
	.info = legionix_hwmon_info,
};

/* ─── audited BIOS Graphics Device EFI provider ────────────────────── */

#if IS_ENABLED(CONFIG_EFI)
static int legionix_bios_setup_read_locked(void *context, u32 *attributes,
					   u8 *payload)
{
	unsigned long size = LEGIONIX_BIOS_SETUP_SIZE;
	efi_status_t status;

	(void)context;
	status = efivar_get_variable(legionix_bios_setup_name,
				     &legionix_bios_setup_guid,
				     attributes, &size, payload);
	if (status != EFI_SUCCESS) {
		if (status == EFI_BUFFER_TOO_SMALL ||
		    size != LEGIONIX_BIOS_SETUP_SIZE)
			return -EPROTO;
		return efi_status_to_err(status);
	}
	if (size != LEGIONIX_BIOS_SETUP_SIZE ||
	    *attributes != LEGIONIX_BIOS_SETUP_ATTRIBUTES)
		return -EPROTO;
	return 0;
}

static int legionix_bios_setup_write_locked(void *context, u32 attributes,
					    const u8 *payload)
{
	efi_status_t status;

	(void)context;
	if (attributes != LEGIONIX_BIOS_SETUP_ATTRIBUTES)
		return -EPROTO;
	status = efivar_set_variable_locked(
		legionix_bios_setup_name, &legionix_bios_setup_guid,
		attributes, LEGIONIX_BIOS_SETUP_SIZE, (void *)payload, false);
	return status == EFI_SUCCESS ? 0 : efi_status_to_err(status);
}

static int legionix_bios_graphics_read_mode_locked(u32 *mode)
{
	u8 payload[LEGIONIX_BIOS_SETUP_SIZE];
	u32 attributes = 0;
	int err;

	err = legionix_bios_setup_read_locked(NULL, &attributes, payload);
	if (err)
		return err;
	return legionix_bios_graphics_decode_mode(
		payload[LEGIONIX_BIOS_GRAPHICS_OFFSET], mode);
}

static int legionix_bios_graphics_read_mode(u32 *mode)
{
	int err;

	mutex_lock(&legionix_wmi_lock);
	if (!legionix_bios_graphics_caps.readable) {
		err = -EOPNOTSUPP;
		goto out_unlock;
	}
	if (!efivar_is_available()) {
		err = -ENODEV;
		goto out_unlock;
	}
	err = efivar_lock();
	if (err)
		goto out_unlock;
	err = legionix_bios_graphics_read_mode_locked(mode);
	efivar_unlock();
out_unlock:
	mutex_unlock(&legionix_wmi_lock);
	return err;
}

/* Caller already holds legionix_wmi_lock (or module init is single-threaded). */
static int legionix_bios_graphics_read_mode_for_wmi(u32 *mode)
{
	int err;

	if (!legionix_bios_graphics_caps.readable)
		return -EOPNOTSUPP;
	if (!efivar_is_available())
		return -ENODEV;
	err = efivar_lock();
	if (err)
		return err;
	err = legionix_bios_graphics_read_mode_locked(mode);
	efivar_unlock();
	return err;
}

static void legionix_discover_bios_graphics(void)
{
	u32 mode;
	bool firmware_writable;
	int err;

	legionix_bios_graphics_caps.dmi_bios_match =
		dmi_check_system(legionix_bios_graphics_dmi_table) > 0;
	if (!legionix_bios_graphics_caps.dmi_bios_match ||
	    !efivar_is_available())
		return;

	err = efivar_lock();
	if (err)
		return;
	err = legionix_bios_graphics_read_mode_locked(&mode);
	firmware_writable = efivar_supports_writes();
	efivar_unlock();
	if (err) {
		pr_warn("legionix-wmi-bridge: audited BIOS Graphics Device variable failed exact read validation (%d)\n",
			err);
		return;
	}

	legionix_bios_graphics_caps.readable = true;
	legionix_bios_graphics_caps.firmware_writable = firmware_writable;
	legionix_bios_graphics_caps.write_enabled =
		experimental_bios_graphics_write &&
		legionix_bios_graphics_caps.firmware_writable;
	pr_info("legionix-wmi-bridge: audited BIOS Graphics Device mode=%u read=1 write=%u (experimental=%u)\n",
		mode, legionix_bios_graphics_caps.write_enabled,
		experimental_bios_graphics_write);
}

/* ─── sysfs on platform_device ──────────────────────────────────────── */

static ssize_t bios_graphics_modes_show(struct device *dev,
					struct device_attribute *attr,
					char *buf)
{
	u32 mode;
	int err;

	err = legionix_bios_graphics_read_mode(&mode);
	if (err)
		return err;
	return sysfs_emit(buf, "%u %u\n",
			  LEGIONIX_BIOS_GRAPHICS_SWITCHABLE,
			  LEGIONIX_BIOS_GRAPHICS_DISCRETE);
}

static DEVICE_ATTR_RO(bios_graphics_modes);

static ssize_t bios_graphics_mode_show(struct device *dev,
				       struct device_attribute *attr,
				       char *buf)
{
	u32 mode;
	int err;

	err = legionix_bios_graphics_read_mode(&mode);
	if (err)
		return err;
	return sysfs_emit(buf, "%u\n", mode);
}

struct legionix_bios_graphics_workspace {
	u8 snapshot[LEGIONIX_BIOS_SETUP_SIZE];
	u8 requested[LEGIONIX_BIOS_SETUP_SIZE];
	u8 observed[LEGIONIX_BIOS_SETUP_SIZE];
};

static ssize_t bios_graphics_mode_store(struct device *dev,
					struct device_attribute *attr,
					const char *buf, size_t count)
{
	struct legionix_bios_graphics_transaction_result result;
	struct legionix_bios_graphics_transaction_io io;
	struct legionix_bios_graphics_workspace *workspace;
	u32 target;
	bool lockout = false;
	int chmod_err, err;

	err = kstrtou32(buf, 10, &target);
	if (err)
		return err;
	if (target > LEGIONIX_BIOS_GRAPHICS_DISCRETE)
		return -EINVAL;
	workspace = kmalloc(sizeof(*workspace), GFP_KERNEL);
	if (!workspace)
		return -ENOMEM;
	io = (struct legionix_bios_graphics_transaction_io) {
		.read = legionix_bios_setup_read_locked,
		.write = legionix_bios_setup_write_locked,
		.expected_attributes = LEGIONIX_BIOS_SETUP_ATTRIBUTES,
		.payload_size = LEGIONIX_BIOS_SETUP_SIZE,
		.mode_offset = LEGIONIX_BIOS_GRAPHICS_OFFSET,
		.snapshot = workspace->snapshot,
		.requested = workspace->requested,
		.observed = workspace->observed,
	};

	mutex_lock(&legionix_wmi_lock);
	if (legionix_bios_graphics_caps.write_lockout) {
		err = -EREMOTEIO;
		goto out_unlock;
	}
	if (!legionix_bios_graphics_caps.readable ||
	    !legionix_bios_graphics_caps.write_enabled) {
		err = -EOPNOTSUPP;
		goto out_unlock;
	}
	if (!efivar_is_available()) {
		err = -EROFS;
		goto out_unlock;
	}
	err = efivar_lock();
	if (err)
		goto out_unlock;
	if (!efivar_supports_writes()) {
		efivar_unlock();
		err = -EROFS;
		goto out_unlock;
	}
	err = legionix_bios_graphics_apply_mode(&io, target, &result);
	efivar_unlock();
	if (result.rollback_failed) {
		WRITE_ONCE(legionix_bios_graphics_caps.write_lockout, true);
		WRITE_ONCE(legionix_bios_graphics_caps.write_enabled, false);
		lockout = true;
		dev_err(dev,
			"BIOS Graphics Device rollback failed (set=%d verify=%d rollback_set=%d rollback_verify=%d); firmware state is unverified and writes are locked for this module lifetime; do not reload to bypass the lockout\n",
			result.setter_error, result.verify_error,
			result.rollback_setter_error,
			result.rollback_verify_error);
	} else if (err && result.setter_attempted) {
		dev_warn(dev,
			 "BIOS Graphics Device transaction failed (%d), exact prior Setup image restored (set=%d verify=%d rollback_set=%d)\n",
			 err, result.setter_error, result.verify_error,
			 result.rollback_setter_error);
	} else if (err) {
		dev_warn(dev,
			 "BIOS Graphics Device transaction rejected before mutation (%d)\n",
			 err);
	}
out_unlock:
	mutex_unlock(&legionix_wmi_lock);
	kfree(workspace);
	if (lockout) {
		/*
		 * Do not update the containing group from this active store
		 * callback: replacing the current kernfs node can deadlock on
		 * its active reference. Remove only the separate modes marker
		 * and downgrade this already-active node in place.
		 */
		sysfs_remove_file(&dev->kobj,
				  &dev_attr_bios_graphics_modes.attr);
		chmod_err = sysfs_chmod_file(&dev->kobj, &attr->attr, 0444);
		if (chmod_err)
			dev_err(dev,
				"BIOS Graphics Device writes are internally locked, but sysfs permission downgrade failed (%d)\n",
				chmod_err);
	}
	if (err)
		return err;
	dev_info(dev, "BIOS Graphics Device verified=%u\n", target);
	return count;
}
#else
static void legionix_discover_bios_graphics(void)
{
}

static int legionix_bios_graphics_read_mode_for_wmi(u32 *mode)
{
	return -EOPNOTSUPP;
}

static ssize_t bios_graphics_modes_show(struct device *dev,
					struct device_attribute *attr,
					char *buf)
{
	return -EOPNOTSUPP;
}

static DEVICE_ATTR_RO(bios_graphics_modes);

static ssize_t bios_graphics_mode_show(struct device *dev,
				       struct device_attribute *attr,
				       char *buf)
{
	return -EOPNOTSUPP;
}

static ssize_t bios_graphics_mode_store(struct device *dev,
					struct device_attribute *attr,
					const char *buf, size_t count)
{
	return -EOPNOTSUPP;
}
#endif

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
 * Lenovo exposes the iGPU policy through either OtherMethod GPU_MODE or
 * GameZone methods 63/64/65, and the display-route bit through either
 * OtherMethod DYNAMIC_DISPLAY or GameZone methods 40/41/42. Complete
 * providers are cross-checked and any split view fails closed.
 */
static const char *legionix_gpu_route_name(enum legionix_gpu_route route)
{
	switch (route) {
	case LEGIONIX_GPU_ROUTE_RAW:
		return "raw";
	case LEGIONIX_GPU_ROUTE_OTHER:
		return "other";
	case LEGIONIX_GPU_ROUTE_GAMEZONE:
		return "gamezone";
	case LEGIONIX_GPU_ROUTE_CONFLICT:
		return "conflict";
	default:
		return "none";
	}
}

static const char *legionix_gpu_policy_name(void)
{
	if (legionix_caps.gpu_policy_conflict)
		return "conflict";
	if (legionix_gamezone_gpu_policy_rw())
		return legionix_other_gpu_policy_rw() ?
			"gamezone+other" : "gamezone";
	if (legionix_other_gpu_policy_rw())
		return "other";
	return "none";
}

static int legionix_wmi_get_gsync(enum legionix_gpu_route route, u32 *value)
{
	switch (route) {
	case LEGIONIX_GPU_ROUTE_OTHER:
		return legionix_wmi_get_feature(LEGIONIX_ATTR_DYNAMIC_DISPLAY,
					       value);
	case LEGIONIX_GPU_ROUTE_GAMEZONE:
		return legionix_wmi_gamezone_get_gsync(value);
	default:
		return -EOPNOTSUPP;
	}
}

static int legionix_wmi_set_gsync(enum legionix_gpu_route route, u8 value)
{
	switch (route) {
	case LEGIONIX_GPU_ROUTE_OTHER:
		return legionix_wmi_set_feature(LEGIONIX_ATTR_DYNAMIC_DISPLAY,
					       value);
	case LEGIONIX_GPU_ROUTE_GAMEZONE:
		return legionix_wmi_gamezone_set_gsync(value);
	default:
		return -EOPNOTSUPP;
	}
}

static int legionix_read_gpu_pair(enum legionix_gpu_route route,
				   struct legionix_gpu_pair *pair)
{
	u32 secondary;
	int err;

	if (route != LEGIONIX_GPU_ROUTE_OTHER &&
	    route != LEGIONIX_GPU_ROUTE_GAMEZONE)
		return -EOPNOTSUPP;
	err = legionix_wmi_get_gpu_policy(&pair->igpu);
	if (err)
		return err;
	err = legionix_wmi_get_gsync(route, &secondary);
	if (err)
		return err;
	if (secondary > 1)
		return -EPROTO;
	pair->gsync = (u8)secondary;

	/* If both routes were proven usable, every read must remain coherent.
	 * The selected route is still the only route used for mutation.
	 */
	if (route == LEGIONIX_GPU_ROUTE_OTHER &&
	    legionix_caps.gamezone_gsync_get &&
	    legionix_caps.gamezone_gsync_set) {
		err = legionix_wmi_gamezone_get_gsync(&secondary);
		if (err)
			return err;
		if (secondary != pair->gsync) {
			pr_warn_ratelimited("legionix-wmi-bridge: GPU display-route conflict: Other=%u GameZone=%u; refusing working-mode access\n",
					    pair->gsync, secondary);
			return -EPROTO;
		}
	}
	return legionix_gpu_pair_domain_valid(pair) ? 0 : -EPROTO;
}

static int legionix_gamezone_bios_route_coherent(
	struct legionix_gpu_pair *pair)
{
	u32 bios_mode, mode;
	int err;

	err = legionix_read_gpu_pair(LEGIONIX_GPU_ROUTE_GAMEZONE, pair);
	if (err)
		return err;
	err = legionix_gpu_mode_from_pair(pair, &mode);
	if (err)
		return err;
	err = legionix_bios_graphics_read_mode_for_wmi(&bios_mode);
	if (err)
		return err;
	return bios_mode ==
		(mode == LEGIONIX_GPU_WORKING_DGPU_ONLY ?
		 LEGIONIX_BIOS_GRAPHICS_DISCRETE :
		 LEGIONIX_BIOS_GRAPHICS_SWITCHABLE) ? 0 : -EUCLEAN;
}

static int legionix_get_gpu_working_mode(u32 *mode)
{
	struct legionix_gpu_pair pair;
	int err;

	if (legionix_gpu_raw_policy_rw()) {
		err = legionix_wmi_get_gpu_policy(&pair.igpu);
		if (err)
			return err;
		if (pair.igpu > LEGIONIX_GPU_WORKING_AUTO)
			return -EPROTO;
		*mode = pair.igpu;
		return 0;
	}
	if (!legionix_gpu_combined_rw())
		return -EOPNOTSUPP;
	err = legionix_read_gpu_pair(legionix_caps.gpu_route, &pair);
	if (err)
		return err;
	return legionix_gpu_mode_from_pair(&pair, mode);
}

struct legionix_gpu_transaction_context {
	enum legionix_gpu_route route;
};

static int legionix_transaction_read_pair(
	void *context, struct legionix_gpu_pair *pair)
{
	struct legionix_gpu_transaction_context *transaction = context;

	return legionix_read_gpu_pair(transaction->route, pair);
}

static int legionix_transaction_set_igpu(void *context, u32 value)
{
	(void)context;
	return legionix_wmi_set_gpu_policy(value);
}

static int legionix_transaction_set_gsync(void *context, u8 value)
{
	struct legionix_gpu_transaction_context *transaction = context;

	return legionix_wmi_set_gsync(transaction->route, value);
}

static void legionix_transaction_delay(void *context)
{
	(void)context;
	msleep(125);
}

static int legionix_wait_gpu_policy(u32 target, u32 *observed)
{
	u32 value = ~0U;
	int attempt, err = 0;

	for (attempt = 0; attempt < 8; attempt++) {
		err = legionix_wmi_get_gpu_policy(&value);
		if (!err && value == target) {
			if (observed)
				*observed = value;
			return 0;
		}
		if (!err && value > LEGIONIX_GPU_WORKING_AUTO)
			err = -EPROTO;
		if (attempt < 7)
			msleep(125);
	}
	if (observed)
		*observed = value;
	return err ? err : -EUCLEAN;
}

static int legionix_restore_gpu_policy(u32 prior)
{
	int err;

	err = legionix_wmi_set_gpu_policy(prior);
	if (err)
		return err;
	return legionix_wait_gpu_policy(prior, NULL);
}

static ssize_t gpu_working_modes_show(struct device *dev,
				      struct device_attribute *attr, char *buf)
{
	struct legionix_gpu_pair pair;
	u32 policy;
	int err;

	mutex_lock(&legionix_wmi_lock);
	if (legionix_gpu_raw_policy_rw())
		err = legionix_wmi_get_gpu_policy(&policy);
	else
		err = legionix_read_gpu_pair(legionix_caps.gpu_route, &pair);
	mutex_unlock(&legionix_wmi_lock);
	if (err)
		return err;
	if (legionix_gpu_raw_policy_rw()) {
		if (policy > LEGIONIX_GPU_WORKING_AUTO)
			return -EPROTO;
		return sysfs_emit(buf, "0 1 2\n");
	}
	if (!legionix_gpu_combined_rw())
		return -EOPNOTSUPP;
	if (!legionix_gpu_pair_canonical(&pair))
		return -EPROTO;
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

static int legionix_apply_gpu_policy(struct device *dev, u32 target)
{
	u32 before, observed = ~0U;
	int err, read_err, rollback_err, write_err;

	if (!legionix_gpu_raw_policy_rw() ||
	    target > LEGIONIX_GPU_WORKING_AUTO)
		return -EOPNOTSUPP;

	mutex_lock(&legionix_wmi_lock);
	err = legionix_wmi_get_gpu_policy(&before);
	if (err)
		goto out_unlock;
	if (before > LEGIONIX_GPU_WORKING_AUTO) {
		err = -EPROTO;
		goto out_unlock;
	}
	if (before == target) {
		err = 0;
		goto out_unlock;
	}

	write_err = legionix_wmi_set_gpu_policy(target);
	if (write_err) {
		/*
		 * A failed ACPI return may still follow a consumed write. Observe
		 * before deciding whether rollback is necessary.
		 */
		read_err = legionix_wmi_get_gpu_policy(&observed);
		if (!read_err && observed == before) {
			err = write_err;
			goto out_unlock;
		}
		rollback_err = legionix_restore_gpu_policy(before);
		if (rollback_err)
			dev_err(dev,
				"raw GPU policy write failed (%d), observed=%u read_err=%d, rollback also failed (%d)\n",
				write_err, observed, read_err, rollback_err);
		else
			dev_warn(dev,
				 "raw GPU policy write failed (%d), prior policy %u restored\n",
				 write_err, before);
		err = write_err;
		goto out_unlock;
	}

	err = legionix_wait_gpu_policy(target, &observed);
	if (err)
		dev_warn(dev,
			 "raw GPU policy read-back pending or mismatched (%d); requested=%u observed=%u; not rolling back a possibly queued firmware transition\n",
			 err, target, observed);
out_unlock:
	mutex_unlock(&legionix_wmi_lock);
	return err;
}

static struct device_attribute dev_attr_gpu_working_modes;
static struct device_attribute dev_attr_deactivate_dgpu;

static ssize_t gpu_working_mode_store(struct device *dev,
				      struct device_attribute *attr,
				      const char *buf, size_t count)
{
	struct legionix_gpu_transaction_context context = {
		.route = legionix_caps.gpu_route,
	};
	struct legionix_gpu_transaction_io io = {
		.context = &context,
		.read_pair = legionix_transaction_read_pair,
		.set_igpu = legionix_transaction_set_igpu,
		.set_gsync = legionix_transaction_set_gsync,
		.delay = legionix_transaction_delay,
		/*
		 * LLT documents that Hybrid/GPU Working Mode transitions are
		 * not instantaneous and may need up to ten seconds while the
		 * EC reconnects the dGPU. Give the synchronous GameZone route
		 * a bounded twelve-second window before verified rollback.
		 */
		.readback_attempts =
			context.route == LEGIONIX_GPU_ROUTE_GAMEZONE ? 96 : 8,
		/*
		 * Method 65 policy changes are paired with method 64 and remain
		 * read-back verified. Method 42 is different: MACN38WW AML sends
		 * a next-boot EC mailbox command (0x25/0x26), while method 41
		 * reads the settled current-boot MSMF bit. LLT likewise accepts
		 * method 42 without immediate read-back and requires a restart.
		 */
		.rollback_on_readback_failure =
			context.route == LEGIONIX_GPU_ROUTE_GAMEZONE,
		.gsync_set_is_queued =
			context.route == LEGIONIX_GPU_ROUTE_GAMEZONE,
	};
	struct legionix_gpu_transaction_result result;
	bool lockout = false;
	u32 target;
	int chmod_err, err;

	err = kstrtou32(buf, 10, &target);
	if (err)
		return err;
	if (target > LEGIONIX_GPU_WORKING_DGPU_ONLY)
		return -EINVAL;
	if (legionix_gpu_raw_policy_rw()) {
		if (target > LEGIONIX_GPU_WORKING_AUTO)
			return -EINVAL;
		err = legionix_apply_gpu_policy(dev, target);
		return err ? err : count;
	}
	if (!legionix_gpu_combined_rw())
		return -EOPNOTSUPP;

	mutex_lock(&legionix_wmi_lock);
	if (legionix_caps.gpu_write_lockout) {
		err = -EREMOTEIO;
		goto out_unlock;
	}
	err = legionix_gpu_apply_mode(&io, target, &result);
	if (!err && result.reboot_pending)
		dev_info(dev,
			 "GPU transition route=%s accepted as next-boot request; requested=%u current_boot=(%u,%u); reboot required for display-route read-back\n",
			 legionix_gpu_route_name(context.route), target,
			 result.observed.igpu, result.observed.gsync);
	if (err) {
		if (result.rollback_error) {
			WRITE_ONCE(legionix_caps.gpu_write_lockout, true);
			lockout = true;
			dev_err(dev,
				"GPU transition route=%s failed (setter=%d verify=%d failed_observed=(%u,%u)), exact rollback also failed (setter=%d verify=%d result=%d); observed=(%u,%u); writes locked for this module lifetime\n",
				legionix_gpu_route_name(context.route),
				result.setter_error, result.verify_error,
				result.failed_observed.igpu,
				result.failed_observed.gsync,
				result.rollback_setter_error,
				result.rollback_verify_error,
				result.rollback_error,
				result.observed.igpu, result.observed.gsync);
		} else if (result.setter_error)
			dev_warn(dev,
				 "GPU transition route=%s setter failed (%d), exact prior pair restored; observed=(%u,%u)\n",
				 legionix_gpu_route_name(context.route),
				 result.setter_error, result.observed.igpu,
				 result.observed.gsync);
		else if (result.verify_error &&
			 context.route == LEGIONIX_GPU_ROUTE_GAMEZONE)
			dev_warn(dev,
				 "GPU transition route=%s read-back failed (%d), failed_observed=(%u,%u), exact prior pair restored=(%u,%u)\n",
				 legionix_gpu_route_name(context.route),
				 result.verify_error,
				 result.failed_observed.igpu,
				 result.failed_observed.gsync,
				 result.observed.igpu,
				 result.observed.gsync);
		else if (result.setter_succeeded)
			dev_warn(dev,
				 "GPU transition route=%s read-back pending or mismatched (%d); observed=(%u,%u); not rolling back a possibly queued firmware transition\n",
				 legionix_gpu_route_name(context.route), err,
				 result.observed.igpu, result.observed.gsync);
		else
			dev_warn(dev,
				 "GPU transition route=%s refused before mutation (%d); observed=(%u,%u)\n",
				 legionix_gpu_route_name(context.route), err,
				 result.observed.igpu, result.observed.gsync);
	}
out_unlock:
	mutex_unlock(&legionix_wmi_lock);
	if (lockout) {
		sysfs_remove_file(&dev->kobj,
				  &dev_attr_gpu_working_modes.attr);
		sysfs_remove_file(&dev->kobj, &dev_attr_deactivate_dgpu.attr);
		chmod_err = sysfs_chmod_file(&dev->kobj, &attr->attr, 0444);
		if (chmod_err)
			dev_err(dev,
				"GPU writes are internally locked, but sysfs permission downgrade failed (%d)\n",
				chmod_err);
	}
	return err ? err : count;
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
	u32 mode;
	u32 v;
	int err = kstrtou32(buf, 10, &v);

	if (err)
		return err;
	if (v != 1)
		return -EINVAL;
	mutex_lock(&legionix_wmi_lock);
	err = legionix_get_gpu_working_mode(&mode);
	if (err)
		goto out_unlock;
	if (mode == LEGIONIX_GPU_WORKING_DGPU_ONLY) {
		err = -EPERM;
		goto out_unlock;
	}
	err = legionix_wmi_set_feature(LEGIONIX_ATTR_DGPU_NOTIFY, 1);
out_unlock:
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
	u8 before[LEGIONIX_FAN_CURVE_POINTS];
	u8 read_back[LEGIONIX_FAN_CURVE_POINTS] = { 0 };
	u8 rollback_back[LEGIONIX_FAN_CURVE_POINTS] = { 0 };
	int i, attempt, err, write_err, rollback_err = 0;

	if (parsed != LEGIONIX_FAN_CURVE_POINTS)
		return -EINVAL;
	for (i = 0; i < LEGIONIX_FAN_CURVE_POINTS; i++) {
		if (tmp[i] < LEGIONIX_FAN_CURVE_MIN_LEVEL ||
		    tmp[i] > LEGIONIX_FAN_CURVE_MAX_LEVEL)
			return -EINVAL;
		if (i && tmp[i] < tmp[i - 1])
			return -EINVAL;
		levels[i] = (u8)tmp[i];
	}
	mutex_lock(&legionix_wmi_lock);
	err = legionix_wmi_get_fan_curve(before);
	if (err)
		goto out_unlock;
	for (i = 1; i < LEGIONIX_FAN_CURVE_POINTS; i++) {
		if (before[i] < before[i - 1]) {
			err = -EPROTO;
			goto out_unlock;
		}
	}
	write_err = legionix_wmi_set_fan_curve(levels);
	if (write_err) {
		/*
		 * ACPI can report a method error after firmware consumed part or
		 * all of the buffer. Direct sysfs callers need the same rollback
		 * guarantee as HAL, so observe the state before deciding it is
		 * safe to return the method error.
		 */
		err = legionix_wmi_get_fan_curve(read_back);
		if (!err && !memcmp(before, read_back, sizeof(before))) {
			err = write_err;
			goto out_unlock;
		}
		goto rollback;
	}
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
	write_err = err;
rollback:
	rollback_err = legionix_wmi_set_fan_curve(before);
	if (!rollback_err) {
		for (attempt = 0; attempt < 8; attempt++) {
			rollback_err =
				legionix_wmi_get_fan_curve(rollback_back);
			if (!rollback_err &&
			    !memcmp(before, rollback_back, sizeof(before)))
				break;
			if (attempt < 7)
				msleep(125);
		}
		if (!rollback_err &&
		    memcmp(before, rollback_back, sizeof(before)))
			rollback_err = -EUCLEAN;
	}
	if (rollback_err)
		dev_err(dev,
			"fan curve apply failed (%d), rollback failed (%d); requested=%*ph observed=%*ph prior=%*ph rollback_observed=%*ph\n",
			write_err, rollback_err,
			LEGIONIX_FAN_CURVE_POINTS, levels,
			LEGIONIX_FAN_CURVE_POINTS, read_back,
			LEGIONIX_FAN_CURVE_POINTS, before,
			LEGIONIX_FAN_CURVE_POINTS, rollback_back);
	else
		dev_warn(dev,
			 "fan curve apply failed (%d), prior curve restored; requested=%*ph observed=%*ph prior=%*ph\n",
			 write_err,
			 LEGIONIX_FAN_CURVE_POINTS, levels,
			 LEGIONIX_FAN_CURVE_POINTS, read_back,
			 LEGIONIX_FAN_CURVE_POINTS, before);
	err = write_err;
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
	u32 offset, points, mode_id, fan_id, sensor_id, temps, i;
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
			mode_id = get_unaligned_le16(data + offset +
				LEGIONIX_FAN_TABLE_MODE_OFFSET);
			fan_id = get_unaligned_le16(data + offset +
				LEGIONIX_FAN_TABLE_FAN_ID_OFFSET);
			sensor_id = get_unaligned_le32(data + offset +
				LEGIONIX_FAN_TABLE_SENSOR_ID_OFFSET);
			temps = get_unaligned_le32(data + offset +
				LEGIONIX_FAN_TABLE_SENSOR_COUNT_OFFSET);
			if (!points || points > LEGIONIX_FAN_TABLE_MAX_POINTS ||
			    points != temps || mode_id > 0xff ||
			    fan_id > 0xff || sensor_id > 0xff) {
				at = -EPROTO;
				break;
			}
			at += sysfs_emit_at(buf, at,
				"instance=%d mode=%u fan_id=%u sensor_id=%u speeds=",
				instance, mode_id, fan_id, sensor_id);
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

static ssize_t capdata00_show(struct device *dev,
			      struct device_attribute *attr, char *buf)
{
	struct legionix_capdata00 record;
	ssize_t at = 0;
	int count, instance, err;

	count = wmi_instance_count(LEGIONIX_CAPDATA00_GUID);
	if (count <= 0)
		return count ? count : -ENODATA;
	mutex_lock(&legionix_wmi_lock);
	for (instance = 0; instance < count && at < PAGE_SIZE - 96; instance++) {
		err = legionix_wmi_get_capdata00((u8)instance, &record);
		if (err) {
			at = err;
			break;
		}
		at += sysfs_emit_at(buf, at,
			"instance=%d id=0x%08x support=0x%08x default=%u\n",
			instance, record.id, record.supported,
			record.default_value);
	}
	mutex_unlock(&legionix_wmi_lock);
	return at ? at : -ENODATA;
}

static ssize_t capdata01_show(struct device *dev,
			      struct device_attribute *attr, char *buf)
{
	struct legionix_capdata01 record;
	ssize_t at = 0;
	int count, instance, err;

	count = wmi_instance_count(LEGIONIX_CAPDATA01_GUID);
	if (count <= 0)
		return count ? count : -ENODATA;
	mutex_lock(&legionix_wmi_lock);
	for (instance = 0; instance < count && at < PAGE_SIZE - 144; instance++) {
		err = legionix_wmi_get_capdata01((u8)instance, &record);
		if (err) {
			at = err;
			break;
		}
		at += sysfs_emit_at(buf, at,
			"instance=%d id=0x%08x support=0x%08x default=%u step=%u min=%u max=%u\n",
			instance, record.base.id, record.base.supported,
			record.base.default_value, record.step,
			record.min_value, record.max_value);
	}
	mutex_unlock(&legionix_wmi_lock);
	return at ? at : -ENODATA;
}

static ssize_t profile_tunables_show(struct device *dev,
				     struct device_attribute *attr, char *buf)
{
	struct legionix_capdata01 record;
	ssize_t at = 0;
	u32 current_value;
	int count, instance, err;

	if (!legionix_caps.capdata01_complete)
		return -ENODATA;
	count = wmi_instance_count(LEGIONIX_CAPDATA01_GUID);
	if (count <= 0 || count > U8_MAX + 1)
		return count < 0 ? count : -ENODATA;

	mutex_lock(&legionix_wmi_lock);
	for (instance = 0; instance < count; instance++) {
		err = legionix_wmi_get_capdata01((u8)instance, &record);
		if (err) {
			at = err;
			break;
		}
		if (!legionix_profile_tunable_record(&record))
			continue;
		err = legionix_wmi_get_feature(record.base.id, &current_value);
		if (err) {
			at = err;
			break;
		}
		/* Compact fixed-field ABI: at most 5 profiles × 9 allowlisted
		 * tunables fits in one sysfs page. Never return a partial list. */
		if (at > PAGE_SIZE - 80) {
			at = -EOVERFLOW;
			break;
		}
		at += sysfs_emit_at(buf, at, "%08x %08x %u %u %u %u %u\n",
			record.base.id, record.base.supported, current_value,
			record.base.default_value, record.step,
			record.min_value, record.max_value);
	}
	mutex_unlock(&legionix_wmi_lock);
	return at ? at : -ENODATA;
}

static ssize_t profile_tunables_store(struct device *dev,
				      struct device_attribute *attr,
				      const char *buf, size_t count)
{
	struct legionix_capdata01 record;
	u32 attr_id, value, before, observed = 0;
	char trailing;
	int err, set_err, read_err = -EIO, attempt;

	if (sscanf(buf, "%x %u %c", &attr_id, &value, &trailing) != 2)
		return -EINVAL;
	if (!legionix_caps.capdata01_complete ||
	    !legionix_profile_tunable_id(attr_id) ||
	    !legionix_standard_profile_mode(attr_id))
		return -EOPNOTSUPP;

	mutex_lock(&legionix_wmi_lock);
	err = legionix_wmi_find_capdata01(attr_id, &record);
	if (err)
		goto out;
	if (!legionix_profile_tunable_record(&record)) {
		err = -EOPNOTSUPP;
		goto out;
	}
	if (value < record.min_value || value > record.max_value ||
	    (value - record.min_value) % record.step) {
		err = -ERANGE;
		goto out;
	}
	err = legionix_wmi_get_feature(attr_id, &before);
	if (err)
		goto out;
	if (before < record.min_value || before > record.max_value ||
	    (before - record.min_value) % record.step) {
		err = -EPROTO;
		goto out;
	}
	if (before == value) {
		err = 0;
		goto out;
	}

	set_err = legionix_wmi_set_feature(attr_id, value);
	for (attempt = 0; attempt < 8; attempt++) {
		read_err = legionix_wmi_get_feature(attr_id, &observed);
		if (!read_err && observed == value) {
			err = 0;
			goto out;
		}
		if (attempt < 7)
			msleep(125);
	}

	/* Method 18 may consume a write even when ACPI reports an error.
	 * Restore the exact prior value after every unverified result. */
	err = legionix_wmi_set_feature(attr_id, before);
	if (err)
		goto rollback_failed;
	for (attempt = 0; attempt < 8; attempt++) {
		read_err = legionix_wmi_get_feature(attr_id, &observed);
		if (!read_err && observed == before) {
			err = set_err ? set_err : -EREMOTEIO;
			goto out;
		}
		if (attempt < 7)
			msleep(125);
	}

rollback_failed:
	pr_err("legionix-wmi-bridge: profile tunable 0x%08x rollback failed; before=%u observed=%u set_err=%d read_err=%d\n",
	       attr_id, before, observed, set_err, read_err);
	err = -EREMOTEIO;
out:
	mutex_unlock(&legionix_wmi_lock);
	if (err)
		return err;
	pr_info("legionix-wmi-bridge: profile tunable 0x%08x verified=%u\n",
		attr_id, value);
	return count;
}

static ssize_t capabilities_show(struct device *dev,
				 struct device_attribute *attr, char *buf)
{
	return sysfs_emit(buf,
		"other_instance=%d gamezone_instance=%d fan_method_instance=%d capdata00=%u capdata00_complete=%u capdata01=%u capdata01_complete=%u profile_tunables=%u fan_mask=0x%02x fan_identity_mask=0x%02x gpu_mode_get=%u gpu_mode_set=%u gpu_policy=%s gpu_policy_conflict=%u bios_graphics_route_conflict=%u gpu_route=%s gpu_raw_policy_rw=%u gpu_combined_rw=%u gpu_write_lockout=%u gpu_status_get=%u dynamic_display_get=%u dynamic_display_set=%u dynamic_display_unsupported=%u gamezone_gsync_support=0x%x gamezone_gsync_probe_readable=%u gamezone_gsync_probe_status=%u gamezone_gsync_get=%u gamezone_gsync_set=%u gamezone_igpu_support=0x%x gamezone_igpu_get=%u gamezone_igpu_set=%u bios_graphics_dmi_bios=%u bios_graphics_read=%u bios_graphics_firmware_write=%u bios_graphics_write=%u bios_graphics_write_lockout=%u dgpu_notify_set=%u cpu_temperature_get=%u gpu_temperature_get=%u fan_curve_get=%u fan_curve_set=%u fan_table_data=%u\n",
		legionix_caps.other_instance,
		legionix_caps.gamezone_instance,
		legionix_caps.fan_method_instance,
		legionix_caps.capdata00_present,
		legionix_caps.capdata00_complete,
		legionix_caps.capdata01_present,
		legionix_caps.capdata01_complete,
		legionix_caps.profile_tunables,
		legionix_caps.fan_mask,
		legionix_caps.fan_identity_mask,
		legionix_caps.gpu_mode_get,
		legionix_caps.gpu_mode_set,
		legionix_gpu_policy_name(),
		legionix_caps.gpu_policy_conflict,
		legionix_caps.bios_graphics_route_conflict,
		legionix_gpu_route_name(legionix_caps.gpu_route),
		legionix_gpu_raw_policy_rw(),
		legionix_gpu_combined_rw(),
		READ_ONCE(legionix_caps.gpu_write_lockout),
		legionix_caps.gpu_status_get,
		legionix_caps.dynamic_display_get,
		legionix_caps.dynamic_display_set,
		legionix_caps.dynamic_display_unsupported,
		legionix_caps.gamezone_gsync_support,
		legionix_caps.gamezone_gsync_probe_readable,
		legionix_caps.gamezone_gsync_probe_status,
		legionix_caps.gamezone_gsync_get,
		legionix_caps.gamezone_gsync_set,
		legionix_caps.gamezone_igpu_support,
		legionix_caps.gamezone_igpu_get,
		legionix_caps.gamezone_igpu_set,
		legionix_bios_graphics_caps.dmi_bios_match,
		legionix_bios_graphics_caps.readable,
		legionix_bios_graphics_caps.firmware_writable,
		READ_ONCE(legionix_bios_graphics_caps.write_enabled),
		READ_ONCE(legionix_bios_graphics_caps.write_lockout),
		legionix_caps.dgpu_notify_set,
		legionix_caps.cpu_temperature_get,
		legionix_caps.gpu_temperature_get,
		legionix_caps.fan_curve_get,
		legionix_caps.fan_curve_set,
		legionix_caps.fan_table_data);
}

static DEVICE_ATTR_RW(bios_graphics_mode);
static DEVICE_ATTR_RO(gpu_mode);
static DEVICE_ATTR_RO(gpu_mode_status);
static DEVICE_ATTR_RO(gpu_working_modes);
static DEVICE_ATTR_RW(gpu_working_mode);
static DEVICE_ATTR_WO(deactivate_dgpu);
static DEVICE_ATTR_RW(fan_curve);
static DEVICE_ATTR_RO(fan_max_rpm);
static DEVICE_ATTR_RO(fan_table_data_raw);
static DEVICE_ATTR_RO(fan_table);
static DEVICE_ATTR_RO(capdata00);
static DEVICE_ATTR_RO(capdata01);
static DEVICE_ATTR_RW(profile_tunables);
static DEVICE_ATTR_RO(capabilities);

static struct attribute *legionix_sysfs_attrs[] = {
	&dev_attr_bios_graphics_modes.attr,
	&dev_attr_bios_graphics_mode.attr,
	&dev_attr_gpu_mode.attr,
	&dev_attr_gpu_mode_status.attr,
	&dev_attr_gpu_working_modes.attr,
	&dev_attr_gpu_working_mode.attr,
	&dev_attr_deactivate_dgpu.attr,
	&dev_attr_fan_curve.attr,
	&dev_attr_fan_max_rpm.attr,
	&dev_attr_fan_table_data_raw.attr,
	&dev_attr_fan_table.attr,
	&dev_attr_capdata00.attr,
	&dev_attr_capdata01.attr,
	&dev_attr_profile_tunables.attr,
	&dev_attr_capabilities.attr,
	NULL,
};

static umode_t legionix_sysfs_is_visible(struct kobject *kobj,
					 struct attribute *attr, int index)
{
	if (attr == &dev_attr_capabilities.attr)
		return 0444;
	if (attr == &dev_attr_bios_graphics_modes.attr)
		return READ_ONCE(legionix_bios_graphics_caps.write_enabled) &&
		       !READ_ONCE(legionix_bios_graphics_caps.write_lockout) ?
		       0444 : 0;
	if (attr == &dev_attr_bios_graphics_mode.attr) {
		if (!legionix_bios_graphics_caps.readable)
			return 0;
		return READ_ONCE(legionix_bios_graphics_caps.write_enabled) &&
		       !READ_ONCE(legionix_bios_graphics_caps.write_lockout) ?
		       0644 : 0444;
	}
	if (attr == &dev_attr_capdata00.attr)
		return legionix_caps.capdata00_present ? 0444 : 0;
	if (attr == &dev_attr_capdata01.attr)
		return legionix_caps.capdata01_present ? 0444 : 0;
	if (attr == &dev_attr_profile_tunables.attr)
		return legionix_caps.profile_tunables ? 0644 : 0;
	if (attr == &dev_attr_gpu_mode.attr)
		return legionix_caps.gpu_mode_get ? 0444 : 0;
	if (attr == &dev_attr_gpu_mode_status.attr)
		return legionix_caps.gpu_status_get ? 0444 : 0;
	if (attr == &dev_attr_gpu_working_modes.attr)
		return !READ_ONCE(legionix_caps.gpu_write_lockout) &&
		       (legionix_gpu_raw_policy_rw() ||
			legionix_gpu_combined_rw()) ? 0444 : 0;
	if (attr == &dev_attr_gpu_working_mode.attr) {
		if (legionix_gpu_raw_policy_rw() ||
		    legionix_gpu_combined_rw())
			return READ_ONCE(legionix_caps.gpu_write_lockout) ?
				0444 : 0644;
		return 0;
	}
	if (attr == &dev_attr_deactivate_dgpu.attr)
		return !READ_ONCE(legionix_caps.gpu_write_lockout) &&
		       legionix_caps.dgpu_notify_set &&
		       legionix_gpu_combined_rw() ? 0200 : 0;
	if (attr == &dev_attr_fan_curve.attr) {
		if (legionix_caps.fan_curve_set)
			return 0644;
		return legionix_caps.fan_curve_get ? 0444 : 0;
	}
	if (attr == &dev_attr_fan_max_rpm.attr ||
	    attr == &dev_attr_fan_table_data_raw.attr ||
	    attr == &dev_attr_fan_table.attr)
		return legionix_caps.fan_table_data ? 0444 : 0;
	return 0;
}

static const struct attribute_group legionix_sysfs_group = {
	.attrs = legionix_sysfs_attrs,
	.is_visible = legionix_sysfs_is_visible,
};

/* ─── module init/exit ──────────────────────────────────────────────── */

static struct platform_device *legionix_pdev;

static void legionix_discover_capabilities(void)
{
	struct legionix_capdata00 capdata00;
	struct legionix_capdata01 capdata01;
	u8 levels[LEGIONIX_FAN_CURVE_POINTS];
	u32 support, value, attr, other_status = 0;
	u32 gamezone_gsync_support = 0, gamezone_gsync_status = ~0U;
	u32 gamezone_igpu_support = 0, gamezone_igpu_status = ~0U;
	u32 other_policy_status = ~0U;
	int count, channel, instance, gamezone_count;
	int gamezone_gsync_support_err = -ENODEV;
	int gamezone_gsync_status_err = -ENODEV;
	int gamezone_igpu_support_err = -ENODEV;
	int gamezone_igpu_status_err = -ENODEV;
	int other_status_err = -EOPNOTSUPP;
	int other_policy_status_err = -EOPNOTSUPP;
	enum legionix_other_route_capability other_route =
		LEGIONIX_OTHER_ROUTE_UNKNOWN;

	count = wmi_instance_count(LEGIONIX_OTHER_GUID);
	if (count == 1)
		legionix_caps.other_instance = 0;
	else if (count > 1)
		pr_warn("legionix-wmi-bridge: refusing ambiguous Other WMI instance count %d\n",
			count);

	gamezone_count = wmi_instance_count(LEGIONIX_GAMEZONE_GUID);
	if (gamezone_count == 1)
		legionix_caps.gamezone_instance = 0;
	else if (gamezone_count > 1)
		pr_warn("legionix-wmi-bridge: refusing ambiguous GameZone WMI instance count %d\n",
			gamezone_count);

	count = wmi_instance_count(LEGIONIX_FAN_GUID);
	if (count == 1)
		legionix_caps.fan_method_instance = 0;
	else if (count > 1)
		pr_warn("legionix-wmi-bridge: refusing ambiguous Fan WMI instance count %d\n",
			count);

	legionix_caps.capdata00_present =
		wmi_instance_count(LEGIONIX_CAPDATA00_GUID) > 0;
	legionix_caps.capdata00_complete = legionix_caps.capdata00_present;
	if (legionix_caps.capdata00_complete) {
		count = wmi_instance_count(LEGIONIX_CAPDATA00_GUID);
		if (count > U8_MAX + 1) {
			legionix_caps.capdata00_complete = false;
		} else {
			for (instance = 0; instance < count; instance++) {
				if (legionix_wmi_get_capdata00((u8)instance,
							      &capdata00)) {
					legionix_caps.capdata00_complete = false;
					break;
				}
			}
		}
		if (!legionix_caps.capdata00_complete)
			pr_warn("legionix-wmi-bridge: Capability Data 00 is incomplete; refusing capability-by-absence fallbacks\n");
	}
	legionix_caps.capdata01_present =
		wmi_instance_count(LEGIONIX_CAPDATA01_GUID) > 0;
	legionix_caps.capdata01_complete = legionix_caps.capdata01_present;
	if (legionix_caps.capdata01_complete) {
		count = wmi_instance_count(LEGIONIX_CAPDATA01_GUID);
		if (count > U8_MAX + 1) {
			legionix_caps.capdata01_complete = false;
		} else {
			for (instance = 0; instance < count; instance++) {
				if (legionix_wmi_get_capdata01((u8)instance,
							      &capdata01)) {
					legionix_caps.capdata01_complete = false;
					break;
				}
				if (legionix_profile_tunable_record(&capdata01))
					legionix_caps.profile_tunables = true;
			}
		}
		if (!legionix_caps.capdata01_complete) {
			legionix_caps.profile_tunables = false;
			pr_warn("legionix-wmi-bridge: Capability Data 01 is incomplete; refusing profile-tunable writes\n");
		}
	}
	legionix_caps.fan_table_data =
		wmi_instance_count(LEGIONIX_FAN_TABLE_DATA_GUID) > 0;

	if (legionix_caps.other_instance >= 0) {
		for (channel = 0; channel < LEGIONIX_MAX_FANS; channel++) {
			attr = legionix_attr_id(LEGIONIX_ATTR_DEV_FAN,
				LEGIONIX_ATTR_FEATURE_RPM,
				LEGIONIX_ATTR_MODE_NONE, (u8)(channel + 1));
			support = legionix_wmi_capdata00_support(attr);
			if ((legionix_caps.capdata00_present &&
			     !legionix_supports(support, LEGIONIX_SUPPORT_GET)) ||
			    legionix_wmi_get_fan_rpm(channel, &value))
				continue;
			legionix_caps.fan_mask |= BIT(channel);
			if (legionix_caps.capdata00_complete &&
			    (attr == LEGIONIX_ATTR_CPU_FAN_RPM ||
			     attr == LEGIONIX_ATTR_GPU_FAN_RPM) &&
			    legionix_supports(support, LEGIONIX_SUPPORT_GET))
				legionix_caps.fan_identity_mask |= BIT(channel);
		}

		support = legionix_wmi_capdata00_support(
			LEGIONIX_ATTR_GPU_MODE);
		legionix_caps.gpu_mode_get =
			legionix_supports(support, LEGIONIX_SUPPORT_GET);
		legionix_caps.gpu_mode_set =
			legionix_supports(support,
				LEGIONIX_SUPPORT_GET | LEGIONIX_SUPPORT_SET);
		if (!legionix_caps.capdata00_present)
			legionix_caps.gpu_mode_get =
				!legionix_wmi_get_feature(
					LEGIONIX_ATTR_GPU_MODE, &value) &&
				value <= LEGIONIX_GPU_WORKING_AUTO;

		support = legionix_wmi_capdata00_support(
			LEGIONIX_ATTR_GPU_MODE_STATUS);
		legionix_caps.gpu_status_get =
			legionix_supports(support, LEGIONIX_SUPPORT_GET);
		if (!legionix_caps.capdata00_present)
			legionix_caps.gpu_status_get =
				!legionix_wmi_get_feature(
					LEGIONIX_ATTR_GPU_MODE_STATUS, &value) &&
				value <= 1;

		support = legionix_wmi_capdata00_support(
			LEGIONIX_ATTR_DYNAMIC_DISPLAY);
		/*
		 * A complete CapData table whose DYNAMIC_DISPLAY row is absent
		 * OR declared with the VALID bit clear (16APH8 reports
		 * support=0x6) is an authoritative "no usable dynamic-display
		 * route"; raw policy 0/1/2 stays exposed. Only a failed or
		 * partial CapData query remains UNKNOWN.
		 */
		legionix_caps.dynamic_display_unsupported =
			legionix_caps.capdata00_complete &&
			!(support & LEGIONIX_SUPPORT_VALID);
		legionix_caps.dynamic_display_get =
			legionix_supports(support, LEGIONIX_SUPPORT_GET);
		legionix_caps.dynamic_display_set =
			legionix_supports(support,
				LEGIONIX_SUPPORT_GET | LEGIONIX_SUPPORT_SET);
		/*
		 * No probe fallback for DYNAMIC_DISPLAY: firmware answers Get
		 * on unimplemented attributes with the CapData default
		 * (observed 1 on 16APH8), so a successful unknown read is not
		 * evidence of a live display route and must never enable
		 * combined-mode inference (docs/knowledge/03).
		 */

		support = legionix_wmi_capdata00_support(
			LEGIONIX_ATTR_DGPU_NOTIFY);
		legionix_caps.dgpu_notify_set =
			legionix_supports(support, LEGIONIX_SUPPORT_SET);

		support = legionix_wmi_capdata00_support(
			LEGIONIX_ATTR_CPU_TEMPERATURE);
		legionix_caps.cpu_temperature_get =
			legionix_caps.capdata00_complete &&
			legionix_supports(support, LEGIONIX_SUPPORT_GET) &&
			!legionix_wmi_get_temperature(
				LEGIONIX_ATTR_CPU_TEMPERATURE, &value);

		support = legionix_wmi_capdata00_support(
			LEGIONIX_ATTR_GPU_TEMPERATURE);
		legionix_caps.gpu_temperature_get =
			legionix_caps.capdata00_complete &&
			legionix_supports(support, LEGIONIX_SUPPORT_GET) &&
			!legionix_wmi_get_temperature(
				LEGIONIX_ATTR_GPU_TEMPERATURE, &value);
	}

	if (legionix_caps.gamezone_instance >= 0) {
		gamezone_gsync_support_err =
			legionix_wmi_gamezone_gsync_support(&gamezone_gsync_support);
		if (!gamezone_gsync_support_err) {
			legionix_caps.gamezone_gsync_support =
				gamezone_gsync_support;
		}
		/*
		 * Probe the documented read-only method even when method 40
		 * reports zero. Lenovo Legion Toolkit defines methods 40/41/42
		 * as one support/get/set family, but some firmware may hide the
		 * support bit in Discrete mode. A valid method-41 response is
		 * diagnostic evidence only: the normal capability gate below
		 * still requires support > 0 before enabling method 42.
		 */
		gamezone_gsync_status_err =
			legionix_wmi_gamezone_get_gsync(&gamezone_gsync_status);
		if (!gamezone_gsync_status_err) {
			legionix_caps.gamezone_gsync_probe_readable = true;
			legionix_caps.gamezone_gsync_probe_status =
				gamezone_gsync_status;
		}

		gamezone_igpu_support_err =
			legionix_wmi_gamezone_igpu_support(&gamezone_igpu_support);
		if (!gamezone_igpu_support_err) {
			legionix_caps.gamezone_igpu_support =
				gamezone_igpu_support;
			if (gamezone_igpu_support > 0)
				gamezone_igpu_status_err =
					legionix_wmi_gamezone_get_igpu(&gamezone_igpu_status);
		}
	}
	if (legionix_gamezone_state_usable(gamezone_count,
					   gamezone_gsync_support_err,
					   gamezone_gsync_support,
					   gamezone_gsync_status_err,
					   gamezone_gsync_status, 1)) {
		legionix_caps.gamezone_gsync_support = gamezone_gsync_support;
		legionix_caps.gamezone_gsync_get = true;
		/* Method 42 is the documented setter paired with support/get.
		 * It is not probed by mutation during module discovery.
		 */
		legionix_caps.gamezone_gsync_set = true;
	}
	if (legionix_gamezone_state_usable(gamezone_count,
					   gamezone_igpu_support_err,
					   gamezone_igpu_support,
					   gamezone_igpu_status_err,
					   gamezone_igpu_status,
					   LEGIONIX_GPU_WORKING_AUTO)) {
		legionix_caps.gamezone_igpu_support = gamezone_igpu_support;
		legionix_caps.gamezone_igpu_get = true;
		/* Method 65 is the documented setter paired with 63/64. It is
		 * never mutation-probed during module discovery.
		 */
		legionix_caps.gamezone_igpu_set = true;
	}

	/*
	 * When both policy families are complete, establish one coherent view
	 * before exposing any mutation. Continue checking on every later read.
	 */
	if (legionix_other_gpu_policy_rw() &&
	    legionix_gamezone_gpu_policy_rw()) {
		other_policy_status_err =
			legionix_wmi_get_feature(LEGIONIX_ATTR_GPU_MODE,
						 &other_policy_status);
		if (other_policy_status_err ||
		    other_policy_status > LEGIONIX_GPU_WORKING_AUTO ||
		    other_policy_status != gamezone_igpu_status) {
			legionix_caps.gpu_policy_conflict = true;
			pr_warn("legionix-wmi-bridge: Other and GameZone GPU policies are not coherent (Other=%u err=%d, GameZone=%u); refusing GPU working-mode mutation\n",
				other_policy_status, other_policy_status_err,
				gamezone_igpu_status);
		}
	}

	if (legionix_caps.capdata00_complete) {
		if (legionix_caps.dynamic_display_get &&
		    legionix_caps.dynamic_display_set) {
			other_route = LEGIONIX_OTHER_ROUTE_RW;
			other_status_err = legionix_wmi_get_feature(
				LEGIONIX_ATTR_DYNAMIC_DISPLAY, &other_status);
			if (!other_status_err && other_status > 1)
				other_status_err = -EPROTO;
		} else if (legionix_caps.dynamic_display_unsupported) {
			other_route = LEGIONIX_OTHER_ROUTE_UNSUPPORTED;
		}
	}

	if (legionix_gpu_policy_rw()) {
		if (other_route != LEGIONIX_OTHER_ROUTE_RW ||
		    !other_status_err)
			legionix_caps.gpu_route = legionix_select_gpu_route(
				legionix_other_gpu_policy_rw(),
				legionix_gamezone_gpu_policy_rw(),
				other_route,
				legionix_caps.gamezone_gsync_get &&
					legionix_caps.gamezone_gsync_set,
				(u8)other_status,
				(u8)gamezone_gsync_status);
	}
	if (legionix_caps.gpu_route == LEGIONIX_GPU_ROUTE_CONFLICT)
		pr_warn("legionix-wmi-bridge: Other and GameZone display routes disagree (%u != %u); refusing GPU working-mode mutation\n",
			other_status, gamezone_gsync_status);

	if (legionix_caps.fan_method_instance >= 0 &&
	    !legionix_wmi_get_fan_curve(levels)) {
		legionix_caps.fan_curve_get = true;
		/*
		 * Methods 5/6 are a validated paired family ABI. No guessed method
		 * is called here; write exposure follows a successful exact-shape
		 * method-5 read and is still range/read-back checked per request.
		 */
		legionix_caps.fan_curve_set = true;
		for (channel = 1; channel < LEGIONIX_FAN_CURVE_POINTS;
		     channel++) {
			if (levels[channel] < levels[channel - 1]) {
				pr_warn("legionix-wmi-bridge: refusing fan writes because the firmware's current curve is non-monotonic\n");
				legionix_caps.fan_curve_set = false;
				break;
			}
		}
	}
}

static int __init legionix_init(void)
{
	struct legionix_gpu_pair pair;
	struct device *hwmon;
	int err;

	legionix_discover_bios_graphics();
	legionix_discover_capabilities();
	if (legionix_caps.gpu_route == LEGIONIX_GPU_ROUTE_GAMEZONE &&
	    legionix_bios_graphics_caps.readable) {
		/*
		 * Require the boot's settled GameZone state to agree with Setup.
		 * Method 42 itself is restart-required and Setup may retain the
		 * current-boot choice until POST, so transaction read-back uses
		 * methods 41/64 rather than requiring an immediate Setup change.
		 * Keep Setup read-only; do not advertise a second writer whose
		 * EFI Runtime path may be security-rejected and whose side
		 * effects are incomplete.
		 */
		WRITE_ONCE(legionix_bios_graphics_caps.write_enabled, false);
		err = legionix_gamezone_bios_route_coherent(&pair);
		if (err) {
			legionix_caps.bios_graphics_route_conflict = true;
			legionix_caps.gpu_route = LEGIONIX_GPU_ROUTE_RAW;
			pr_warn("legionix-wmi-bridge: GameZone and audited BIOS Graphics Device routes are not coherent (%d); display-route writes suppressed, policy-only modes retained\n",
				err);
		} else {
			pr_info("legionix-wmi-bridge: coherent GameZone/BIOS GPU route confirmed; BIOS Graphics Device provider kept read-only\n");
		}
	}
	if (legionix_caps.other_instance < 0 &&
	    legionix_caps.gamezone_instance < 0 &&
	    legionix_caps.fan_method_instance < 0 &&
	    !legionix_caps.capdata00_present &&
	    !legionix_caps.capdata01_present &&
	    !legionix_caps.fan_table_data &&
	    !legionix_bios_graphics_caps.readable)
		return -ENODEV;

	legionix_pdev = platform_device_register_simple("legionix-wmi-bridge",
							PLATFORM_DEVID_NONE,
							NULL, 0);
	if (IS_ERR(legionix_pdev))
		return PTR_ERR(legionix_pdev);

	if (legionix_caps.fan_mask ||
	    legionix_caps.cpu_temperature_get ||
	    legionix_caps.gpu_temperature_get) {
		hwmon = devm_hwmon_device_register_with_info(
			&legionix_pdev->dev, "legionix", NULL,
			&legionix_hwmon_chip_info, NULL);
		if (IS_ERR(hwmon)) {
			err = PTR_ERR(hwmon);
			goto err_unregister;
		}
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
MODULE_DESCRIPTION("Capability-gated Lenovo Legion WMI bridge and diagnostics");
MODULE_VERSION(LEGIONIX_WMI_BRIDGE_VERSION);
MODULE_LICENSE("GPL");
#if IS_ENABLED(CONFIG_EFI)
#if LINUX_VERSION_CODE >= KERNEL_VERSION(6, 13, 0)
MODULE_IMPORT_NS("EFIVAR");
#else
MODULE_IMPORT_NS(EFIVAR);
#endif
#endif
