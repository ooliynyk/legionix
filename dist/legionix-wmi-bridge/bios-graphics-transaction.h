/* SPDX-License-Identifier: GPL-2.0 */
#ifndef LEGIONIX_BIOS_GRAPHICS_TRANSACTION_H
#define LEGIONIX_BIOS_GRAPHICS_TRANSACTION_H

#ifdef __KERNEL__
#include <linux/errno.h>
#include <linux/string.h>
#include <linux/types.h>
#else
#include <errno.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <string.h>
typedef uint8_t u8;
typedef uint32_t u32;
#endif

#ifndef EREMOTEIO
#define EREMOTEIO 121
#endif

#define LEGIONIX_BIOS_GRAPHICS_SWITCHABLE 0u
#define LEGIONIX_BIOS_GRAPHICS_DISCRETE   1u
#define LEGIONIX_BIOS_GRAPHICS_RAW_SWITCHABLE 4u
#define LEGIONIX_BIOS_GRAPHICS_RAW_DISCRETE   1u

struct legionix_bios_graphics_transaction_io {
	void *context;
	int (*read)(void *context, u32 *attributes, u8 *payload);
	int (*write)(void *context, u32 attributes, const u8 *payload);
	u32 expected_attributes;
	size_t payload_size;
	size_t mode_offset;
	u8 *snapshot;
	u8 *requested;
	u8 *observed;
};

struct legionix_bios_graphics_transaction_result {
	bool setter_attempted;
	int setter_error;
	int verify_error;
	int rollback_setter_error;
	int rollback_verify_error;
	bool rollback_failed;
};

static inline bool legionix_bios_graphics_raw_mode_valid(u8 raw_mode)
{
	return raw_mode == LEGIONIX_BIOS_GRAPHICS_RAW_SWITCHABLE ||
		raw_mode == LEGIONIX_BIOS_GRAPHICS_RAW_DISCRETE;
}

static inline int legionix_bios_graphics_decode_mode(u8 raw_mode, u32 *mode)
{
	if (raw_mode == LEGIONIX_BIOS_GRAPHICS_RAW_SWITCHABLE) {
		*mode = LEGIONIX_BIOS_GRAPHICS_SWITCHABLE;
		return 0;
	}
	if (raw_mode == LEGIONIX_BIOS_GRAPHICS_RAW_DISCRETE) {
		*mode = LEGIONIX_BIOS_GRAPHICS_DISCRETE;
		return 0;
	}
	return -EPROTO;
}

static inline int legionix_bios_graphics_encode_mode(u32 mode, u8 *raw_mode)
{
	switch (mode) {
	case LEGIONIX_BIOS_GRAPHICS_SWITCHABLE:
		*raw_mode = LEGIONIX_BIOS_GRAPHICS_RAW_SWITCHABLE;
		return 0;
	case LEGIONIX_BIOS_GRAPHICS_DISCRETE:
		*raw_mode = LEGIONIX_BIOS_GRAPHICS_RAW_DISCRETE;
		return 0;
	default:
		return -EINVAL;
	}
}

static inline bool legionix_bios_graphics_image_equal(
	const struct legionix_bios_graphics_transaction_io *io,
	u32 attributes, const u8 *payload, u32 expected_attributes,
	const u8 *expected_payload)
{
	return attributes == expected_attributes &&
		!memcmp(payload, expected_payload, io->payload_size);
}

/*
 * Apply one exact Setup-variable image transaction.
 *
 * The caller owns the firmware-wide lock for the complete call. Both read()
 * and write() must address the same exact variable and reject an unexpected
 * payload size. Any unverified setter result is followed by a full snapshot
 * restore and full byte-for-byte read-back.
 */
static inline int legionix_bios_graphics_apply_mode(
	const struct legionix_bios_graphics_transaction_io *io, u32 mode,
	struct legionix_bios_graphics_transaction_result *result)
{
	u32 snapshot_attributes = 0;
	u32 observed_attributes = 0;
	u8 requested_raw;
	int err;

	if (!result)
		return -EINVAL;
	memset(result, 0, sizeof(*result));
	if (!io || !io->read || !io->write || !io->snapshot ||
	    !io->requested || !io->observed || !io->payload_size ||
	    io->mode_offset >= io->payload_size)
		return -EINVAL;
	err = legionix_bios_graphics_encode_mode(mode, &requested_raw);
	if (err)
		return err;

	err = io->read(io->context, &snapshot_attributes, io->snapshot);
	if (err)
		return err;
	if (snapshot_attributes != io->expected_attributes ||
	    !legionix_bios_graphics_raw_mode_valid(
		    io->snapshot[io->mode_offset]))
		return -EPROTO;
	if (io->snapshot[io->mode_offset] == requested_raw)
		return 0;

	memcpy(io->requested, io->snapshot, io->payload_size);
	io->requested[io->mode_offset] = requested_raw;
	result->setter_attempted = true;
	result->setter_error = io->write(io->context, snapshot_attributes,
					 io->requested);
	result->verify_error = io->read(io->context, &observed_attributes,
					io->observed);
	if (!result->setter_error && !result->verify_error &&
	    legionix_bios_graphics_image_equal(
		    io, observed_attributes, io->observed,
		    snapshot_attributes, io->requested))
		return 0;

	/*
	 * Firmware may consume a write even when its EFI status reports an
	 * error. Restore unconditionally after every setter error or mismatch.
	 * A rollback setter error is harmless only when full read-back proves
	 * that the exact snapshot is nevertheless active.
	 */
	result->rollback_setter_error =
		io->write(io->context, snapshot_attributes, io->snapshot);
	result->rollback_verify_error =
		io->read(io->context, &observed_attributes, io->observed);
	if (result->rollback_verify_error ||
	    !legionix_bios_graphics_image_equal(
		    io, observed_attributes, io->observed,
		    snapshot_attributes, io->snapshot)) {
		result->rollback_failed = true;
		return -EREMOTEIO;
	}

	if (result->setter_error)
		return result->setter_error;
	if (result->verify_error)
		return result->verify_error;
	return -EUCLEAN;
}

#endif
