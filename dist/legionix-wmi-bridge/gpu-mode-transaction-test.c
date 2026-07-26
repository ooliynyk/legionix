/* SPDX-License-Identifier: GPL-2.0 */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "gpu-mode-transaction.h"

enum operation {
	OP_READ,
	OP_SET_IGPU_0,
	OP_SET_IGPU_1,
	OP_SET_IGPU_2,
	OP_SET_GSYNC_0,
	OP_SET_GSYNC_1,
};

struct fake_firmware {
	struct legionix_gpu_pair pair;
	enum operation operations[64];
	size_t operation_count;
	int fail_operation;
	int second_fail_operation;
	bool mutate_before_failure;
	bool ignore_successful_write;
};

static void record(struct fake_firmware *fake, enum operation operation)
{
	if (fake->operation_count >= sizeof(fake->operations) /
		    sizeof(fake->operations[0]))
		abort();
	fake->operations[fake->operation_count++] = operation;
}

static int fake_read(void *context, struct legionix_gpu_pair *pair)
{
	struct fake_firmware *fake = context;

	record(fake, OP_READ);
	*pair = fake->pair;
	return 0;
}

static int fake_set_igpu(void *context, u32 value)
{
	struct fake_firmware *fake = context;
	enum operation operation = OP_SET_IGPU_0 + value;

	record(fake, operation);
	if (fake->fail_operation == (int)fake->operation_count ||
	    fake->second_fail_operation == (int)fake->operation_count) {
		if (fake->mutate_before_failure)
			fake->pair.igpu = value;
		return -EIO;
	}
	if (!fake->ignore_successful_write)
		fake->pair.igpu = value;
	return 0;
}

static int fake_set_gsync(void *context, u8 value)
{
	struct fake_firmware *fake = context;
	enum operation operation = value ? OP_SET_GSYNC_1 : OP_SET_GSYNC_0;

	record(fake, operation);
	if (fake->fail_operation == (int)fake->operation_count ||
	    fake->second_fail_operation == (int)fake->operation_count) {
		if (fake->mutate_before_failure)
			fake->pair.gsync = value;
		return -EIO;
	}
	if (!fake->ignore_successful_write)
		fake->pair.gsync = value;
	return 0;
}

static struct legionix_gpu_transaction_io io_for(struct fake_firmware *fake)
{
	return (struct legionix_gpu_transaction_io) {
		.context = fake,
		.read_pair = fake_read,
		.set_igpu = fake_set_igpu,
		.set_gsync = fake_set_gsync,
		.readback_attempts = 2,
	};
}

static void expect(bool condition, const char *message)
{
	if (!condition) {
		fprintf(stderr, "FAIL: %s\n", message);
		exit(1);
	}
}

static size_t setter_count(const struct fake_firmware *fake)
{
	size_t count = 0;
	size_t i;

	for (i = 0; i < fake->operation_count; i++)
		if (fake->operations[i] != OP_READ)
			count++;
	return count;
}

static void test_route_matrix(void)
{
	enum legionix_gpu_route route;

	expect(!legionix_gamezone_state_usable(0, 0, 2, 0, 0, 1),
	       "missing GameZone is unusable");
	expect(legionix_gamezone_state_usable(1, 0, 2, 0, 0, 1),
	       "one supported GameZone instance is usable");
	expect(!legionix_gamezone_state_usable(2, 0, 2, 0, 0, 1),
	       "ambiguous GameZone instances are unusable");
	expect(!legionix_gamezone_state_usable(1, -EIO, 2, 0, 0, 1),
	       "GameZone support error is unusable");
	expect(!legionix_gamezone_state_usable(1, 0, 0, 0, 0, 1),
	       "GameZone support zero is unusable");
	expect(!legionix_gamezone_state_usable(1, 0, 2, -EIO, 0, 1),
	       "GameZone status error is unusable");
	expect(!legionix_gamezone_state_usable(1, 0, 2, 0, 2, 1),
	       "GameZone status outside 0/1 is unusable");
	expect(legionix_gamezone_state_usable(1, 0, 1, 0, 2, 2),
	       "GameZone iGPU policy accepts the documented 0/1/2 domain");
	expect(!legionix_gamezone_state_usable(1, 0, 1, 0, 3, 2),
	       "GameZone iGPU policy rejects undocumented state 3");
	expect(legionix_select_gpu_route(
		       true, false, LEGIONIX_OTHER_ROUTE_UNSUPPORTED,
		       true, 0, 0) ==
		       LEGIONIX_GPU_ROUTE_GAMEZONE,
	       "GameZone supplements an authoritatively unsupported Other route");
	expect(legionix_select_gpu_route(
		       true, false, LEGIONIX_OTHER_ROUTE_UNSUPPORTED,
		       false, 0, 0) ==
		       LEGIONIX_GPU_ROUTE_RAW,
	       "raw policy remains available without GameZone");
	expect(legionix_select_gpu_route(
		       true, false, LEGIONIX_OTHER_ROUTE_RW, true, 0, 0) ==
		       LEGIONIX_GPU_ROUTE_OTHER,
	       "coherent Other route remains primary");
	expect(legionix_select_gpu_route(
		       true, false, LEGIONIX_OTHER_ROUTE_RW, true, 0, 1) ==
		       LEGIONIX_GPU_ROUTE_CONFLICT,
	       "disagreeing routes fail closed");
	expect(legionix_select_gpu_route(
		       true, false, LEGIONIX_OTHER_ROUTE_UNKNOWN,
		       true, 0, 0) ==
		       LEGIONIX_GPU_ROUTE_NONE,
	       "GameZone cannot override unknown Other capability");
	expect(legionix_select_gpu_route(
		       false, false, LEGIONIX_OTHER_ROUTE_UNSUPPORTED,
		       true, 0, 0) ==
		       LEGIONIX_GPU_ROUTE_NONE,
	       "GPU policy CapData remains mandatory");
	route = legionix_select_gpu_route(false, true,
					  LEGIONIX_OTHER_ROUTE_UNKNOWN,
					  false, 0, 0);
	expect(route == LEGIONIX_GPU_ROUTE_RAW,
	       "GameZone policy independently exposes its native modes");
	route = legionix_select_gpu_route(false, true,
					  LEGIONIX_OTHER_ROUTE_UNKNOWN,
					  true, 0, 0);
	expect(route == LEGIONIX_GPU_ROUTE_GAMEZONE,
	       "complete GameZone policy and GSync families expose four modes");
}

static void test_pair_codec(void)
{
	struct legionix_gpu_pair pair;
	u32 mode;
	u32 input;

	for (input = 0; input <= 3; input++) {
		expect(!legionix_gpu_pair_for_mode(input, &pair),
		       "mode packs to canonical pair");
		expect(!legionix_gpu_mode_from_pair(&pair, &mode) &&
			       mode == input,
		       "canonical pair round trips");
	}
	pair = (struct legionix_gpu_pair) { .igpu = 1, .gsync = 1 };
	expect(legionix_gpu_mode_from_pair(&pair, &mode) == -EPROTO,
	       "non-canonical pair is rejected");
	pair = (struct legionix_gpu_pair) { .igpu = 3, .gsync = 0 };
	expect(legionix_gpu_mode_from_pair(&pair, &mode) == -EPROTO,
	       "out-of-domain iGPU policy is rejected");
}

static void test_exact_sequences_and_noop(void)
{
	struct legionix_gpu_transaction_result result;
	struct fake_firmware fake = {
		.pair = { .igpu = 1, .gsync = 0 },
	};
	struct legionix_gpu_transaction_io io = io_for(&fake);

	expect(!legionix_gpu_apply_mode(&io, 3, &result),
	       "iGPU-only to dGPU-only applies");
	expect(fake.pair.igpu == 0 && fake.pair.gsync == 1,
	       "dGPU-only canonical pair applied");
	expect(setter_count(&fake) == 2 &&
		       fake.operations[1] == OP_SET_IGPU_0 &&
		       fake.operations[3] == OP_SET_GSYNC_1,
	       "dGPU-only sequence sets iGPU policy before GSync");

	memset(&fake, 0, sizeof(fake));
	fake.pair = (struct legionix_gpu_pair) { .igpu = 0, .gsync = 1 };
	io = io_for(&fake);
	expect(!legionix_gpu_apply_mode(&io, 2, &result),
	       "dGPU-only to Auto applies");
	expect(fake.pair.igpu == 2 && fake.pair.gsync == 0,
	       "Auto canonical pair applied");
	expect(setter_count(&fake) == 2 &&
		       fake.operations[1] == OP_SET_GSYNC_0 &&
		       fake.operations[3] == OP_SET_IGPU_2,
	       "non-dGPU sequence disables GSync before iGPU policy");

	memset(&fake, 0, sizeof(fake));
	fake.pair = (struct legionix_gpu_pair) { .igpu = 0, .gsync = 1 };
	io = io_for(&fake);
	expect(!legionix_gpu_apply_mode(&io, 3, &result),
	       "no-op transition succeeds");
	expect(setter_count(&fake) == 0, "no-op transition calls no setter");
}

static void test_setter_failure_and_rollback(void)
{
	struct legionix_gpu_transaction_result result;
	struct fake_firmware fake = {
		.pair = { .igpu = 1, .gsync = 0 },
		.fail_operation = 4,
		.mutate_before_failure = true,
	};
	struct legionix_gpu_transaction_io io = io_for(&fake);
	int err = legionix_gpu_apply_mode(&io, 3, &result);

	expect(err == -EIO, "explicit second-step error is preserved");
	expect(!result.rollback_error, "rollback succeeds");
	expect(fake.pair.igpu == 1 && fake.pair.gsync == 0,
	       "exact snapshot restored after consumed error");

	memset(&fake, 0, sizeof(fake));
	fake.pair = (struct legionix_gpu_pair) { .igpu = 2, .gsync = 0 };
	fake.fail_operation = 2;
	io = io_for(&fake);
	err = legionix_gpu_apply_mode(&io, 3, &result);
	expect(err == -EIO, "dGPU-only first-step error is preserved");
	expect(fake.pair.igpu == 2 && fake.pair.gsync == 0,
	       "first-step error without mutation preserves snapshot");

	memset(&fake, 0, sizeof(fake));
	fake.pair = (struct legionix_gpu_pair) { .igpu = 0, .gsync = 1 };
	fake.fail_operation = 2;
	fake.mutate_before_failure = true;
	io = io_for(&fake);
	err = legionix_gpu_apply_mode(&io, 1, &result);
	expect(err == -EIO, "explicit first-step error is preserved");
	expect(fake.pair.igpu == 0 && fake.pair.gsync == 1,
	       "dGPU-only snapshot restored after consumed first-step error");

	memset(&fake, 0, sizeof(fake));
	fake.pair = (struct legionix_gpu_pair) { .igpu = 0, .gsync = 1 };
	fake.fail_operation = 4;
	fake.mutate_before_failure = true;
	io = io_for(&fake);
	err = legionix_gpu_apply_mode(&io, 2, &result);
	expect(err == -EIO, "non-dGPU second-step error is preserved");
	expect(fake.pair.igpu == 0 && fake.pair.gsync == 1,
	       "dGPU-only pair restored after non-dGPU second-step error");
}

static void test_rollback_failure_is_reported(void)
{
	struct legionix_gpu_transaction_result result;
	struct fake_firmware fake = {
		.pair = { .igpu = 1, .gsync = 0 },
		.fail_operation = 4,
		.second_fail_operation = 7,
		.mutate_before_failure = true,
	};
	struct legionix_gpu_transaction_io io = io_for(&fake);
	int err = legionix_gpu_apply_mode(&io, 3, &result);

	expect(err == -EREMOTEIO, "rollback failure is elevated");
	expect(result.setter_error == -EIO && result.rollback_error == -EIO,
	       "both setter and rollback errors are retained");
}

static void test_delayed_mismatch_does_not_rollback(void)
{
	struct legionix_gpu_transaction_result result;
	struct fake_firmware fake = {
		.pair = { .igpu = 0, .gsync = 0 },
		.ignore_successful_write = true,
	};
	struct legionix_gpu_transaction_io io = io_for(&fake);
	int err = legionix_gpu_apply_mode(&io, 3, &result);

	expect(err == -EUCLEAN, "successful setter mismatch reports EUCLEAN");
	expect(setter_count(&fake) == 1,
	       "successful delayed mismatch does not trigger rollback setters");
}

static void test_noncanonical_snapshot_is_not_normalized(void)
{
	struct legionix_gpu_transaction_result result;
	struct fake_firmware fake = {
		.pair = { .igpu = 2, .gsync = 1 },
	};
	struct legionix_gpu_transaction_io io = io_for(&fake);

	expect(legionix_gpu_apply_mode(&io, 0, &result) == -EPROTO,
	       "non-canonical snapshot is diagnosed");
	expect(setter_count(&fake) == 0,
	       "non-canonical snapshot is not normalized automatically");
}

int main(void)
{
	test_route_matrix();
	test_pair_codec();
	test_exact_sequences_and_noop();
	test_setter_failure_and_rollback();
	test_rollback_failure_is_reported();
	test_delayed_mismatch_does_not_rollback();
	test_noncanonical_snapshot_is_not_normalized();
	puts("gpu-mode-transaction tests: PASS");
	return 0;
}
