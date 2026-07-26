/* SPDX-License-Identifier: GPL-2.0 */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "bios-graphics-transaction.h"

#define TEST_PAYLOAD_SIZE 32
#define TEST_MODE_OFFSET 17
#define TEST_ATTRIBUTES 0x7u

struct fake_efi {
	u32 attributes;
	u8 payload[TEST_PAYLOAD_SIZE];
	unsigned int reads;
	unsigned int writes;
	unsigned int fail_read;
	unsigned int fail_write;
	unsigned int second_fail_write;
	bool mutate_before_write_error;
	bool corrupt_successful_write;
	bool corrupt_rollback;
	bool change_attributes;
};

static int fake_read(void *context, u32 *attributes, u8 *payload)
{
	struct fake_efi *fake = context;

	fake->reads++;
	if (fake->fail_read == fake->reads)
		return -EIO;
	*attributes = fake->attributes;
	memcpy(payload, fake->payload, sizeof(fake->payload));
	return 0;
}

static int fake_write(void *context, u32 attributes, const u8 *payload)
{
	struct fake_efi *fake = context;
	bool fail;

	fake->writes++;
	fail = fake->fail_write == fake->writes ||
		fake->second_fail_write == fake->writes;
	if (!fail || fake->mutate_before_write_error) {
		fake->attributes = attributes;
		memcpy(fake->payload, payload, sizeof(fake->payload));
	}
	if (!fail && fake->corrupt_successful_write && fake->writes == 1)
		fake->payload[3] ^= 0x5a;
	if (!fail && fake->corrupt_rollback && fake->writes == 2)
		fake->payload[5] ^= 0xa5;
	if (!fail && fake->change_attributes && fake->writes == 1)
		fake->attributes ^= 0x10;
	return fail ? -EIO : 0;
}

struct test_transaction {
	struct fake_efi fake;
	u8 snapshot[TEST_PAYLOAD_SIZE];
	u8 requested[TEST_PAYLOAD_SIZE];
	u8 observed[TEST_PAYLOAD_SIZE];
	struct legionix_bios_graphics_transaction_io io;
};

static void init_transaction(struct test_transaction *transaction, u8 raw_mode)
{
	size_t i;

	memset(transaction, 0, sizeof(*transaction));
	transaction->fake.attributes = TEST_ATTRIBUTES;
	for (i = 0; i < TEST_PAYLOAD_SIZE; i++)
		transaction->fake.payload[i] = (u8)(i * 7u + 3u);
	transaction->fake.payload[TEST_MODE_OFFSET] = raw_mode;
	transaction->io = (struct legionix_bios_graphics_transaction_io) {
		.context = &transaction->fake,
		.read = fake_read,
		.write = fake_write,
		.expected_attributes = TEST_ATTRIBUTES,
		.payload_size = TEST_PAYLOAD_SIZE,
		.mode_offset = TEST_MODE_OFFSET,
		.snapshot = transaction->snapshot,
		.requested = transaction->requested,
		.observed = transaction->observed,
	};
}

static void expect(bool condition, const char *message)
{
	if (!condition) {
		fprintf(stderr, "FAIL: %s\n", message);
		exit(1);
	}
}

static void test_codec_and_domain(void)
{
	u32 mode = ~0u;
	u8 raw = 0;

	expect(!legionix_bios_graphics_decode_mode(4, &mode) && mode == 0,
	       "Switchable raw value decodes to public mode 0");
	expect(!legionix_bios_graphics_decode_mode(1, &mode) && mode == 1,
	       "Discrete raw value decodes to public mode 1");
	expect(legionix_bios_graphics_decode_mode(0, &mode) == -EPROTO,
	       "unknown raw value is rejected");
	expect(!legionix_bios_graphics_encode_mode(0, &raw) && raw == 4,
	       "public Switchable mode encodes to raw value 4");
	expect(!legionix_bios_graphics_encode_mode(1, &raw) && raw == 1,
	       "public Discrete mode encodes to raw value 1");
	expect(legionix_bios_graphics_encode_mode(2, &raw) == -EINVAL,
	       "unknown public mode is rejected");
}

static void test_success_changes_only_mode_byte(void)
{
	struct test_transaction transaction;
	struct legionix_bios_graphics_transaction_result result;
	u8 before[TEST_PAYLOAD_SIZE];

	init_transaction(&transaction, 4);
	memcpy(before, transaction.fake.payload, sizeof(before));
	expect(!legionix_bios_graphics_apply_mode(
		       &transaction.io, LEGIONIX_BIOS_GRAPHICS_DISCRETE,
		       &result),
	       "Switchable to Discrete succeeds");
	before[TEST_MODE_OFFSET] = 1;
	expect(!memcmp(before, transaction.fake.payload, sizeof(before)),
	       "successful transaction preserves every unrelated payload byte");
	expect(transaction.fake.attributes == TEST_ATTRIBUTES,
	       "successful transaction preserves attributes");
	expect(transaction.fake.reads == 2 && transaction.fake.writes == 1,
	       "successful transaction snapshots, sets, and verifies once");
	expect(!result.rollback_failed, "successful transaction does not rollback");
}

static void test_noop_does_not_write(void)
{
	struct test_transaction transaction;
	struct legionix_bios_graphics_transaction_result result;

	init_transaction(&transaction, 1);
	expect(!legionix_bios_graphics_apply_mode(
		       &transaction.io, LEGIONIX_BIOS_GRAPHICS_DISCRETE,
		       &result),
	       "no-op transaction succeeds");
	expect(transaction.fake.reads == 1 && transaction.fake.writes == 0,
	       "no-op transaction only reads the snapshot");
}

static void test_invalid_snapshot_fails_closed(void)
{
	struct test_transaction transaction;
	struct legionix_bios_graphics_transaction_result result;

	init_transaction(&transaction, 4);
	expect(legionix_bios_graphics_apply_mode(
		       &transaction.io, LEGIONIX_BIOS_GRAPHICS_DISCRETE,
		       NULL) == -EINVAL,
	       "missing transaction result is rejected");
	expect(transaction.fake.writes == 0,
	       "invalid transaction arguments cause no mutation");

	init_transaction(&transaction, 4);
	transaction.fake.fail_read = 1;
	expect(legionix_bios_graphics_apply_mode(
		       &transaction.io, LEGIONIX_BIOS_GRAPHICS_DISCRETE,
		       &result) == -EIO,
	       "snapshot read error is preserved");
	expect(transaction.fake.writes == 0,
	       "snapshot read error causes no mutation");

	init_transaction(&transaction, 2);
	expect(legionix_bios_graphics_apply_mode(
		       &transaction.io, LEGIONIX_BIOS_GRAPHICS_DISCRETE,
		       &result) == -EPROTO,
	       "unknown snapshot mode is rejected");
	expect(transaction.fake.writes == 0,
	       "unknown snapshot mode causes no mutation");

	init_transaction(&transaction, 4);
	transaction.fake.attributes = 0x3;
	expect(legionix_bios_graphics_apply_mode(
		       &transaction.io, LEGIONIX_BIOS_GRAPHICS_DISCRETE,
		       &result) == -EPROTO,
	       "unexpected attributes are rejected");
	expect(transaction.fake.writes == 0,
	       "unexpected attributes cause no mutation");
}

static void test_setter_error_always_rolls_back(void)
{
	struct test_transaction transaction;
	struct legionix_bios_graphics_transaction_result result;
	u8 before[TEST_PAYLOAD_SIZE];
	int err;

	init_transaction(&transaction, 4);
	memcpy(before, transaction.fake.payload, sizeof(before));
	transaction.fake.fail_write = 1;
	err = legionix_bios_graphics_apply_mode(
		&transaction.io, LEGIONIX_BIOS_GRAPHICS_DISCRETE, &result);
	expect(err == -EIO, "setter error is preserved after rollback");
	expect(transaction.fake.writes == 2 && transaction.fake.reads == 3,
	       "setter error triggers full rollback and read-back");
	expect(!memcmp(before, transaction.fake.payload, sizeof(before)),
	       "setter error restores exact snapshot");
	expect(!result.rollback_failed, "verified rollback does not lock out");

	init_transaction(&transaction, 4);
	memcpy(before, transaction.fake.payload, sizeof(before));
	transaction.fake.fail_write = 1;
	transaction.fake.mutate_before_write_error = true;
	err = legionix_bios_graphics_apply_mode(
		&transaction.io, LEGIONIX_BIOS_GRAPHICS_DISCRETE, &result);
	expect(err == -EIO, "consumed setter error is preserved");
	expect(!memcmp(before, transaction.fake.payload, sizeof(before)),
	       "consumed setter error restores exact full snapshot");
}

static void test_full_image_mismatch_rolls_back(void)
{
	struct test_transaction transaction;
	struct legionix_bios_graphics_transaction_result result;
	u8 before[TEST_PAYLOAD_SIZE];

	init_transaction(&transaction, 4);
	memcpy(before, transaction.fake.payload, sizeof(before));
	transaction.fake.corrupt_successful_write = true;
	expect(legionix_bios_graphics_apply_mode(
		       &transaction.io, LEGIONIX_BIOS_GRAPHICS_DISCRETE,
		       &result) == -EUCLEAN,
	       "unrelated-byte mismatch is reported");
	expect(!memcmp(before, transaction.fake.payload, sizeof(before)),
	       "unrelated-byte mismatch restores exact snapshot");
	expect(transaction.fake.writes == 2 && transaction.fake.reads == 3,
	       "unrelated-byte mismatch performs rollback and read-back");

	init_transaction(&transaction, 4);
	memcpy(before, transaction.fake.payload, sizeof(before));
	transaction.fake.change_attributes = true;
	expect(legionix_bios_graphics_apply_mode(
		       &transaction.io, LEGIONIX_BIOS_GRAPHICS_DISCRETE,
		       &result) == -EUCLEAN,
	       "attribute mismatch is reported");
	expect(transaction.fake.attributes == TEST_ATTRIBUTES &&
		       !memcmp(before, transaction.fake.payload, sizeof(before)),
	       "attribute mismatch restores attributes and full payload");
}

static void test_verify_error_rolls_back(void)
{
	struct test_transaction transaction;
	struct legionix_bios_graphics_transaction_result result;
	u8 before[TEST_PAYLOAD_SIZE];

	init_transaction(&transaction, 4);
	memcpy(before, transaction.fake.payload, sizeof(before));
	transaction.fake.fail_read = 2;
	expect(legionix_bios_graphics_apply_mode(
		       &transaction.io, LEGIONIX_BIOS_GRAPHICS_DISCRETE,
		       &result) == -EIO,
	       "post-set read error is preserved after rollback");
	expect(!memcmp(before, transaction.fake.payload, sizeof(before)),
	       "post-set read error restores exact snapshot");
	expect(!result.rollback_failed,
	       "verified rollback after read error does not lock out");
}

static void test_rollback_failure_requests_lockout(void)
{
	struct test_transaction transaction;
	struct legionix_bios_graphics_transaction_result result;

	init_transaction(&transaction, 4);
	transaction.fake.corrupt_successful_write = true;
	transaction.fake.corrupt_rollback = true;
	expect(legionix_bios_graphics_apply_mode(
		       &transaction.io, LEGIONIX_BIOS_GRAPHICS_DISCRETE,
		       &result) == -EREMOTEIO,
	       "rollback mismatch is elevated");
	expect(result.rollback_failed,
	       "rollback mismatch requests persistent write lockout");

	init_transaction(&transaction, 4);
	transaction.fake.corrupt_successful_write = true;
	transaction.fake.fail_read = 3;
	expect(legionix_bios_graphics_apply_mode(
		       &transaction.io, LEGIONIX_BIOS_GRAPHICS_DISCRETE,
		       &result) == -EREMOTEIO,
	       "rollback read error is elevated");
	expect(result.rollback_failed,
	       "rollback read error requests persistent write lockout");

	init_transaction(&transaction, 4);
	transaction.fake.corrupt_successful_write = true;
	transaction.fake.second_fail_write = 2;
	expect(legionix_bios_graphics_apply_mode(
		       &transaction.io, LEGIONIX_BIOS_GRAPHICS_DISCRETE,
		       &result) == -EREMOTEIO,
	       "unconsumed rollback setter error is elevated");
	expect(result.rollback_setter_error == -EIO &&
		       result.rollback_failed,
	       "unverified rollback setter error requests persistent lockout");
}

static void test_rollback_setter_error_with_exact_readback_is_safe(void)
{
	struct test_transaction transaction;
	struct legionix_bios_graphics_transaction_result result;
	u8 before[TEST_PAYLOAD_SIZE];

	init_transaction(&transaction, 4);
	memcpy(before, transaction.fake.payload, sizeof(before));
	transaction.fake.fail_write = 1;
	transaction.fake.second_fail_write = 2;
	transaction.fake.mutate_before_write_error = true;
	expect(legionix_bios_graphics_apply_mode(
		       &transaction.io, LEGIONIX_BIOS_GRAPHICS_DISCRETE,
		       &result) == -EIO,
	       "original setter error survives consumed rollback error");
	expect(!memcmp(before, transaction.fake.payload, sizeof(before)),
	       "read-back proves consumed rollback restored exact snapshot");
	expect(result.rollback_setter_error == -EIO &&
		       !result.rollback_failed,
	       "verified rollback setter error does not request lockout");
}

int main(void)
{
	test_codec_and_domain();
	test_success_changes_only_mode_byte();
	test_noop_does_not_write();
	test_invalid_snapshot_fails_closed();
	test_setter_error_always_rolls_back();
	test_full_image_mismatch_rolls_back();
	test_verify_error_rolls_back();
	test_rollback_failure_requests_lockout();
	test_rollback_setter_error_with_exact_readback_is_safe();
	puts("bios-graphics-transaction tests: PASS");
	return 0;
}
