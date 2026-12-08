# Third-party toolchain and CPython build. The actual fork transpilers are
# independent of these targets; they operate on the optimized Wasm module.

CPYTHON_VERSION := 3.15.2
CPYTHON_COMMIT := 5e58eaad7c58df58dfa8ea549c87996e01dd1077
CPYTHON_SRC := $(BUILD_DIR)/cpython
CPYTHON_READY := $(BUILD_DIR)/.cpython-source
WASM_BUILD := $(BUILD_DIR)/wasm
CONFIGURED := $(WASM_BUILD)/.configured
OPTIMIZED_PYTHON := $(BUILD_DIR)/cpython.pre.wasm

# The WASI SDK is pinned; use an installed version with WASI_SDK_PATH.
DEFAULT_SDK := $(BUILD_DIR)/wasi-sdk-34.0-x86_64-linux
WASI_SDK_PATH ?= $(DEFAULT_SDK)
SDK_CLANG := $(WASI_SDK_PATH)/bin/clang
$(SDK_CLANG):
ifeq ($(WASI_SDK_PATH),$(DEFAULT_SDK))
	@test "$$(uname -s)/$$(uname -m)" = Linux/x86_64 || \
	    { echo "Set WASI_SDK_PATH to WASI SDK 34 for your platform"; exit 1; }
	mkdir -p "$(BUILD_DIR)"
	curl --fail --location --retry 3 \
	    https://github.com/WebAssembly/wasi-sdk/releases/download/wasi-sdk-34/wasi-sdk-34.0-x86_64-linux.tar.gz \
	    -o "$(BUILD_DIR)/wasi-sdk-34.tar.gz"
	printf '%s  %s\n' b761e3a0721dbae9c09a0059e5fdb2bf917d1b4a8a7b430fb3b5aafb0984b2c4 "$(BUILD_DIR)/wasi-sdk-34.tar.gz" | sha256sum -c -
	tar -xzf "$(BUILD_DIR)/wasi-sdk-34.tar.gz" -C "$(BUILD_DIR)"
else
	@echo "Missing WASI SDK: $@"; exit 1
endif

$(CPYTHON_READY): $(ROOT)/tools/cpython.mk
	mkdir -p "$(BUILD_DIR)"
	test -d "$(CPYTHON_SRC)/.git" || git clone --depth 1 --branch "v$(CPYTHON_VERSION)" \
	    https://github.com/python/cpython.git "$(CPYTHON_SRC)"
	test "$$(git -C "$(CPYTHON_SRC)" rev-parse HEAD)" = "$(CPYTHON_COMMIT)"
	touch "$@"

# CPython uses a matching native interpreter to generate build files.
PYTHON_FOR_BUILD ?= $(shell command -v python3)
HOST_VERSION := $(shell "$(PYTHON_FOR_BUILD)" -c 'import sys; print(".".join(map(str,sys.version_info[:3])))' 2>/dev/null)
ifeq ($(HOST_VERSION),$(CPYTHON_VERSION))
HOST_PYTHON := $(abspath $(PYTHON_FOR_BUILD))
else
HOST_PYTHON := $(BUILD_DIR)/native/python
$(HOST_PYTHON): $(CPYTHON_READY)
	mkdir -p "$(BUILD_DIR)/native"
	cd "$(BUILD_DIR)/native" && "$(CPYTHON_SRC)/configure" --without-ensurepip --disable-test-modules
	$(MAKE) -C "$(BUILD_DIR)/native" -j$(JOBS)
endif

$(CONFIGURED): $(CPYTHON_READY) $(HOST_PYTHON) $(SDK_CLANG) $(ROOT)/runtime/fork-import.h $(ROOT)/tools/cpython.mk
	mkdir -p "$(WASM_BUILD)"
	test "$$(head -1 "$(WASI_SDK_PATH)/VERSION")" = 34.0
	# The forced-include header is not tracked by CPython's object dependencies.
	if [[ -f "$(WASM_BUILD)/Makefile" ]]; then $(MAKE) -C "$(WASM_BUILD)" clean; fi
	cd "$(WASM_BUILD)" && \
	    CONFIG_SITE="$(CPYTHON_SRC)/Platforms/WASI/config.site-wasm32-wasi" \
	    CC="$(SDK_CLANG) --sysroot=$(WASI_SDK_PATH)/share/wasi-sysroot" \
	    CPP="$(SDK_CLANG) -E --sysroot=$(WASI_SDK_PATH)/share/wasi-sysroot" \
	    CXX="$(WASI_SDK_PATH)/bin/clang++ --sysroot=$(WASI_SDK_PATH)/share/wasi-sysroot" \
	    AR="$(WASI_SDK_PATH)/bin/llvm-ar" RANLIB="$(WASI_SDK_PATH)/bin/llvm-ranlib" \
	    PKG_CONFIG_PATH='' PKG_CONFIG_LIBDIR="$(WASI_SDK_PATH)/share/wasi-sysroot/lib/pkgconfig" \
	    CFLAGS="-O2 -g0" CPPFLAGS="-include $(ROOT)/runtime/fork-import.h" \
	    ac_cv_func_fork=yes HOSTRUNNER=false \
	    "$(CPYTHON_SRC)/configure" --host=wasm32-wasi --build="$$("$(CPYTHON_SRC)/config.guess")" \
	    --with-build-python="$(HOST_PYTHON)" --disable-test-modules --without-ensurepip --prefix=/usr/local
	grep -q '^#define HAVE_FORK 1' "$(WASM_BUILD)/pyconfig.h"
	touch "$@"

$(WASM_BUILD)/python.wasm: $(CONFIGURED)
	$(MAKE) -C "$(WASM_BUILD)" -j$(JOBS) python.wasm

$(OPTIMIZED_PYTHON): $(WASM_BUILD)/python.wasm
	cp "$<" "$(BUILD_DIR)/cpython.linked.wasm"
	"$(WASI_SDK_PATH)/bin/llvm-strip" --strip-debug "$(BUILD_DIR)/cpython.linked.wasm"
	"$(WASM_OPT)" "$(BUILD_DIR)/cpython.linked.wasm" -O2 -g -o "$@"

$(SITE)/python315.zip: $(CPYTHON_READY) $(ROOT)/tools/pack-stdlib.py $(HOST_PYTHON)
	mkdir -p "$(SITE)"
	"$(HOST_PYTHON)" "$(ROOT)/tools/pack-stdlib.py" "$(CPYTHON_SRC)/Lib" "$@"
