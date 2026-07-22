obj-m := legionix-wmi-bridge.o

KDIR ?= /lib/modules/$(shell uname -r)/build

# DKMS normally invokes the host default compiler. CachyOS and other kernels
# built with clang reject GCC-only builds because their generated flags are
# compiler-specific. Follow the target kernel's recorded toolchain instead.
KERNEL_USES_CLANG := $(shell test -r $(KDIR)/.config && grep -q '^CONFIG_CC_IS_CLANG=y' $(KDIR)/.config && echo 1)
ifeq ($(KERNEL_USES_CLANG),1)
KERNEL_TOOLCHAIN := LLVM=1 CC=clang
endif

all:
	$(MAKE) -C $(KDIR) M=$(CURDIR) $(KERNEL_TOOLCHAIN) modules

clean:
	$(MAKE) -C $(KDIR) M=$(CURDIR) clean
