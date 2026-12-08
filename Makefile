SHELL := /bin/bash
.SHELLFLAGS := -eu -o pipefail -c
.DEFAULT_GOAL := all

ROOT := $(abspath $(dir $(lastword $(MAKEFILE_LIST))))
BUILD_DIR ?= $(ROOT)/../poc-cpython-build
BUILD_DIR := $(abspath $(BUILD_DIR))
SITE := $(BUILD_DIR)/site
JOBS ?= 12
PORT ?= 8000
WASM_OPT ?= wasm-opt

ifneq ($(filter $(ROOT) $(ROOT)/%,$(BUILD_DIR)),)
$(error BUILD_DIR must be outside the source tree)
endif

export CARGO_HOME ?= $(BUILD_DIR)/cargo-home
export CARGO_TARGET_DIR := $(BUILD_DIR)/target

AOT := $(CARGO_TARGET_DIR)/release/aot-transpiler
CONTINUATION := $(CARGO_TARGET_DIR)/wasm32-unknown-unknown/release/continuation_transpiler.wasm
CARGO_FILES := $(ROOT)/Cargo.toml $(ROOT)/Cargo.lock

include $(ROOT)/tools/cpython.mk

.PHONY: all aot-transpiler continuation-transpiler cpython runtime serve
all: cpython continuation-transpiler runtime

aot-transpiler: $(AOT)
continuation-transpiler: $(SITE)/continuation-transpiler.wasm
cpython: $(SITE)/cpython.wasm $(SITE)/python315.zip

$(AOT): $(CARGO_FILES) $(ROOT)/aot-transpiler/Cargo.toml $(wildcard $(ROOT)/aot-transpiler/src/*.rs)
	cargo build --manifest-path "$(ROOT)/Cargo.toml" --locked --release -p aot-transpiler

$(CONTINUATION): $(CARGO_FILES) $(ROOT)/continuation-transpiler/Cargo.toml $(wildcard $(ROOT)/continuation-transpiler/src/*.rs)
	cargo build --manifest-path "$(ROOT)/Cargo.toml" --locked --release \
	    -p continuation-transpiler --lib --target wasm32-unknown-unknown

$(SITE)/continuation-transpiler.wasm: $(CONTINUATION)
	mkdir -p "$(SITE)"
	"$(WASM_OPT)" "$<" -O3 --strip-debug --strip-producers -o "$@"

# This is the only AOT transformation of the optimized CPython application.
$(SITE)/cpython.wasm: $(OPTIMIZED_PYTHON) $(AOT)
	mkdir -p "$(SITE)"
	"$(AOT)" "$<" "$@"

runtime:
	mkdir -p "$(SITE)"
	cp -R "$(ROOT)/runtime" "$(ROOT)/example" "$(SITE)/"
	printf '%s\n' '<link rel="icon" href="data:,"><meta http-equiv="refresh" content="0;url=example/"><a href="example/">Run CPython fork demo</a>' > "$(SITE)/index.html"

serve: all
	@echo "Open http://127.0.0.1:$(PORT)/example/"
	python3 -m http.server "$(PORT)" --bind 127.0.0.1 --directory "$(SITE)"
