/* SPDX-License-Identifier: GPL-2.0 */
#ifndef LEGIONIX_GPU_MODE_TRANSACTION_H
#define LEGIONIX_GPU_MODE_TRANSACTION_H

#ifdef __KERNEL__
#include <linux/errno.h>
#include <linux/types.h>
#else
#include <errno.h>
#include <stdbool.h>
#include <stdint.h>
typedef uint8_t u8;
typedef uint32_t u32;
#endif

#ifndef EREMOTEIO
#define EREMOTEIO 121
#endif

enum legionix_gpu_route {
	LEGIONIX_GPU_ROUTE_NONE,
	LEGIONIX_GPU_ROUTE_RAW,
	LEGIONIX_GPU_ROUTE_OTHER,
	LEGIONIX_GPU_ROUTE_GAMEZONE,
	LEGIONIX_GPU_ROUTE_CONFLICT,
};

enum legionix_other_route_capability {
	LEGIONIX_OTHER_ROUTE_UNKNOWN,
	LEGIONIX_OTHER_ROUTE_UNSUPPORTED,
	LEGIONIX_OTHER_ROUTE_RW,
};

struct legionix_gpu_pair {
	u32 igpu;
	u8 gsync;
};

struct legionix_gpu_transaction_io {
	void *context;
	int (*read_pair)(void *context, struct legionix_gpu_pair *pair);
	int (*set_igpu)(void *context, u32 value);
	int (*set_gsync)(void *context, u8 value);
	void (*delay)(void *context);
	unsigned int readback_attempts;
};

struct legionix_gpu_transaction_result {
	bool setter_succeeded;
	int setter_error;
	int rollback_error;
	struct legionix_gpu_pair observed;
};

static inline bool legionix_gamezone_state_usable(int instance_count,
						  int support_error,
						  u32 support,
						  int status_error,
						  u32 status,
						  u32 maximum_status)
{
	return instance_count == 1 && !support_error && support > 0 &&
		!status_error && status <= maximum_status;
}

static inline enum legionix_gpu_route legionix_select_gpu_route(
	bool other_policy_rw,
	bool gamezone_policy_rw,
	enum legionix_other_route_capability other,
	bool gamezone_rw,
	u8 other_status,
	u8 gamezone_status)
{
	if (!other_policy_rw && !gamezone_policy_rw)
		return LEGIONIX_GPU_ROUTE_NONE;
	if (other == LEGIONIX_OTHER_ROUTE_RW) {
		if (gamezone_rw && other_status != gamezone_status)
			return LEGIONIX_GPU_ROUTE_CONFLICT;
		return LEGIONIX_GPU_ROUTE_OTHER;
	}
	/*
	 * A complete GameZone 63/64/65 policy family is independent evidence:
	 * it may safely expose its native 0/1/2 domain even when OtherMethod
	 * CapData cannot establish whether DYNAMIC_DISPLAY exists.
	 */
	if (gamezone_policy_rw)
		return gamezone_rw ? LEGIONIX_GPU_ROUTE_GAMEZONE :
			LEGIONIX_GPU_ROUTE_RAW;
	if (other != LEGIONIX_OTHER_ROUTE_UNSUPPORTED)
		return LEGIONIX_GPU_ROUTE_NONE;
	return gamezone_rw ? LEGIONIX_GPU_ROUTE_GAMEZONE :
		LEGIONIX_GPU_ROUTE_RAW;
}

static inline bool legionix_gpu_pair_domain_valid(
	const struct legionix_gpu_pair *pair)
{
	return pair->igpu <= 2 && pair->gsync <= 1;
}

static inline bool legionix_gpu_pair_canonical(
	const struct legionix_gpu_pair *pair)
{
	return legionix_gpu_pair_domain_valid(pair) &&
		(!pair->gsync || pair->igpu == 0);
}

static inline int legionix_gpu_pair_for_mode(
	u32 mode, struct legionix_gpu_pair *pair)
{
	if (mode > 3)
		return -EINVAL;
	pair->igpu = mode == 3 ? 0 : mode;
	pair->gsync = mode == 3;
	return 0;
}

static inline int legionix_gpu_mode_from_pair(
	const struct legionix_gpu_pair *pair, u32 *mode)
{
	if (!legionix_gpu_pair_canonical(pair))
		return -EPROTO;
	*mode = pair->gsync ? 3 : pair->igpu;
	return 0;
}

static inline bool legionix_gpu_pair_equal(
	const struct legionix_gpu_pair *left,
	const struct legionix_gpu_pair *right)
{
	return left->igpu == right->igpu && left->gsync == right->gsync;
}

static inline int legionix_gpu_read_pair(
	const struct legionix_gpu_transaction_io *io,
	struct legionix_gpu_pair *pair)
{
	int err = io->read_pair(io->context, pair);

	if (err)
		return err;
	return legionix_gpu_pair_domain_valid(pair) ? 0 : -EPROTO;
}

static inline int legionix_gpu_wait_pair(
	const struct legionix_gpu_transaction_io *io,
	const struct legionix_gpu_pair *wanted,
	struct legionix_gpu_pair *observed)
{
	unsigned int attempts = io->readback_attempts ?
		io->readback_attempts : 1;
	unsigned int attempt;
	int err = 0;

	for (attempt = 0; attempt < attempts; attempt++) {
		err = legionix_gpu_read_pair(io, observed);
		if (!err && legionix_gpu_pair_equal(observed, wanted))
			return 0;
		if (attempt + 1 < attempts && io->delay)
			io->delay(io->context);
	}
	return err ? err : -EUCLEAN;
}

static inline int legionix_gpu_wait_igpu(
	const struct legionix_gpu_transaction_io *io,
	u32 wanted,
	struct legionix_gpu_pair *observed)
{
	unsigned int attempts = io->readback_attempts ?
		io->readback_attempts : 1;
	unsigned int attempt;
	int err = 0;

	for (attempt = 0; attempt < attempts; attempt++) {
		err = legionix_gpu_read_pair(io, observed);
		if (!err && observed->igpu == wanted)
			return 0;
		if (attempt + 1 < attempts && io->delay)
			io->delay(io->context);
	}
	return err ? err : -EUCLEAN;
}

static inline int legionix_gpu_wait_gsync(
	const struct legionix_gpu_transaction_io *io,
	u8 wanted,
	struct legionix_gpu_pair *observed)
{
	unsigned int attempts = io->readback_attempts ?
		io->readback_attempts : 1;
	unsigned int attempt;
	int err = 0;

	for (attempt = 0; attempt < attempts; attempt++) {
		err = legionix_gpu_read_pair(io, observed);
		if (!err && observed->gsync == wanted)
			return 0;
		if (attempt + 1 < attempts && io->delay)
			io->delay(io->context);
	}
	return err ? err : -EUCLEAN;
}

static inline int legionix_gpu_restore_pair(
	const struct legionix_gpu_transaction_io *io,
	const struct legionix_gpu_pair *snapshot,
	struct legionix_gpu_pair *observed)
{
	struct legionix_gpu_pair active;
	bool active_known;
	int err;

	err = legionix_gpu_read_pair(io, &active);
	active_known = !err;
	if (!active_known)
		active = *snapshot;

	if (!snapshot->gsync) {
		if (!active_known || active.gsync) {
			err = io->set_gsync(io->context, 0);
			if (err)
				return err;
			active.gsync = 0;
			err = active_known ?
				legionix_gpu_wait_pair(io, &active, observed) :
				legionix_gpu_wait_gsync(io, 0, observed);
			if (err)
				return err;
			active = *observed;
			active_known = true;
		}
		if (!active_known || active.igpu != snapshot->igpu) {
			err = io->set_igpu(io->context, snapshot->igpu);
			if (err)
				return err;
			active.igpu = snapshot->igpu;
			err = legionix_gpu_wait_pair(io, &active, observed);
			if (err)
				return err;
		}
	} else {
		if (!active_known || active.igpu != 0) {
			err = io->set_igpu(io->context, 0);
			if (err)
				return err;
			active.igpu = 0;
			err = active_known ?
				legionix_gpu_wait_pair(io, &active, observed) :
				legionix_gpu_wait_igpu(io, 0, observed);
			if (err)
				return err;
			active = *observed;
			active_known = true;
		}
		if (!active_known || !active.gsync) {
			err = io->set_gsync(io->context, 1);
			if (err)
				return err;
			active.gsync = 1;
			err = legionix_gpu_wait_pair(io, &active, observed);
			if (err)
				return err;
		}
	}
	return legionix_gpu_wait_pair(io, snapshot, observed);
}

static inline int legionix_gpu_handle_setter_error(
	const struct legionix_gpu_transaction_io *io,
	const struct legionix_gpu_pair *snapshot,
	int setter_error,
	struct legionix_gpu_transaction_result *result)
{
	int read_err;

	result->setter_error = setter_error;
	read_err = legionix_gpu_read_pair(io, &result->observed);
	if (!read_err && legionix_gpu_pair_equal(&result->observed, snapshot))
		return setter_error;
	result->rollback_error = legionix_gpu_restore_pair(
		io, snapshot, &result->observed);
	return result->rollback_error ? -EREMOTEIO : setter_error;
}

static inline int legionix_gpu_apply_mode(
	const struct legionix_gpu_transaction_io *io,
	u32 mode,
	struct legionix_gpu_transaction_result *result)
{
	struct legionix_gpu_pair snapshot;
	struct legionix_gpu_pair target;
	struct legionix_gpu_pair step;
	int err;

	*result = (struct legionix_gpu_transaction_result) { 0 };
	err = legionix_gpu_pair_for_mode(mode, &target);
	if (err)
		return err;
	err = legionix_gpu_read_pair(io, &snapshot);
	if (err)
		return err;
	result->observed = snapshot;
	if (!legionix_gpu_pair_canonical(&snapshot))
		return -EPROTO;
	if (legionix_gpu_pair_equal(&snapshot, &target))
		return 0;

	step = snapshot;
	if (mode != 3) {
		if (step.gsync) {
			err = io->set_gsync(io->context, 0);
			if (err)
				return legionix_gpu_handle_setter_error(
					io, &snapshot, err, result);
			result->setter_succeeded = true;
			step.gsync = 0;
			err = legionix_gpu_wait_pair(io, &step,
						    &result->observed);
			if (err)
				return err;
		}
		if (step.igpu != target.igpu) {
			err = io->set_igpu(io->context, target.igpu);
			if (err)
				return legionix_gpu_handle_setter_error(
					io, &snapshot, err, result);
			result->setter_succeeded = true;
			step.igpu = target.igpu;
			err = legionix_gpu_wait_pair(io, &step,
						    &result->observed);
			if (err)
				return err;
		}
	} else {
		if (step.igpu != 0) {
			err = io->set_igpu(io->context, 0);
			if (err)
				return legionix_gpu_handle_setter_error(
					io, &snapshot, err, result);
			result->setter_succeeded = true;
			step.igpu = 0;
			err = legionix_gpu_wait_pair(io, &step,
						    &result->observed);
			if (err)
				return err;
		}
		if (!step.gsync) {
			err = io->set_gsync(io->context, 1);
			if (err)
				return legionix_gpu_handle_setter_error(
					io, &snapshot, err, result);
			result->setter_succeeded = true;
			step.gsync = 1;
			err = legionix_gpu_wait_pair(io, &step,
						    &result->observed);
			if (err)
				return err;
		}
	}
	return legionix_gpu_pair_equal(&result->observed, &target) ?
		0 : -EUCLEAN;
}

#endif
