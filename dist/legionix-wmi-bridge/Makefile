obj-m := legionix-wmi-bridge.o

KDIR ?= /lib/modules/$(shell uname -r)/build
HOSTCC ?= cc
LEGIONIX_WMI_BRIDGE_VERSION ?= dev

ccflags-y += -DLEGIONIX_WMI_BRIDGE_VERSION=\"$(LEGIONIX_WMI_BRIDGE_VERSION)\"

# DKMS normally invokes the host default compiler. CachyOS and other kernels
# built with clang reject GCC-only builds because their generated flags are
# compiler-specific. Follow the target kernel's recorded toolchain instead.
KERNEL_USES_CLANG := $(shell test -r $(KDIR)/.config && grep -q '^CONFIG_CC_IS_CLANG=y' $(KDIR)/.config && echo 1)
ifeq ($(KERNEL_USES_CLANG),1)
KERNEL_TOOLCHAIN := LLVM=1 CC=clang
endif

all:
	$(MAKE) -C $(KDIR) M=$(CURDIR) $(KERNEL_TOOLCHAIN) modules

test:
	$(HOSTCC) -std=c11 -Wall -Wextra -Werror -O2 \
		-o gpu-mode-transaction-test gpu-mode-transaction-test.c
	./gpu-mode-transaction-test
	$(HOSTCC) -std=c11 -Wall -Wextra -Werror -O2 \
		-o bios-graphics-transaction-test bios-graphics-transaction-test.c
	./bios-graphics-transaction-test
	./tests/install-lifecycle-test.sh

clean:
	$(MAKE) -C $(KDIR) M=$(CURDIR) clean
	$(RM) gpu-mode-transaction-test bios-graphics-transaction-test
