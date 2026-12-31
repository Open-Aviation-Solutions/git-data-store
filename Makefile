# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

.DEFAULT_GOAL := help

ADDLICENSE_VERSION := v1.2.0
# Installed here, at this version, so that every machine checks with the same one.
ADDLICENSE := $(CURDIR)/.bin/addlicense-$(ADDLICENSE_VERSION)/addlicense
# The release's own binary for this machine, named as the release names it.
ADDLICENSE_PLATFORM := $(subst Darwin,macOS,$(shell uname -s))_$(subst aarch64,arm64,$(shell uname -m))
ADDLICENSE_ARCHIVE := addlicense_$(ADDLICENSE_VERSION)_$(ADDLICENSE_PLATFORM).tar.gz
# From the release's checksums.txt, pinned here so that a replaced asset is refused.
ADDLICENSE_SHA256_Linux_x86_64 := 6924296771234b1ba6c969e109b4459cff75e15b259676b61df874a92734b242
ADDLICENSE_SHA256_Linux_arm64 := b14dde867a6dbcd41fdf45096831bc0f6500bf0134693d38c56701e179f3f353
ADDLICENSE_SHA256_macOS_x86_64 := 335b47a28bab66e39494222f711c22b140d14d6f6d0a08ab9ea7c6f315588c83
ADDLICENSE_SHA256_macOS_arm64 := 0597305c619f7349748e830e38322dbe7d13cf86cf415b289c70f5cecbb4bf63
ADDLICENSE_SHA256 := $(ADDLICENSE_SHA256_$(ADDLICENSE_PLATFORM))
SHA256SUM := $(if $(shell command -v sha256sum),sha256sum,shasum -a 256)

.PHONY: help build test lint fmt fmt-check license-check check-crate web-check web-browser-test web-browser-test-all web-spelling check

help: ## List available targets
	@grep -E '^[a-zA-Z_-]+:.*?## .*$$' $(MAKEFILE_LIST) \
		| awk 'BEGIN {FS = ":.*?## "}; {printf "  \033[36m%-20s\033[0m %s\n", $$1, $$2}'

# No `dev`: these are libraries, with nothing to run.

# Each of the three is done without the crate's optional features and with them
# all: what an application that signs in builds, and one that doesn't.
build: ## Compile the crate, without its features and with them
	cargo build --workspace
	cargo build --workspace --all-features

test: ## Run the tests, without the features and with them
	$(if $(CRATE_ALONE),CRATE_ALONE=1 )cargo test --workspace
	$(if $(CRATE_ALONE),CRATE_ALONE=1 )cargo test --workspace --all-features

lint: ## Lint with clippy, treating warnings as errors
	cargo clippy --workspace --all-targets -- -D warnings
	cargo clippy --workspace --all-targets --all-features -- -D warnings

fmt: ## Format the code
	cargo fmt --all

fmt-check: ## Check formatting without modifying files
	cargo fmt --all --check

$(ADDLICENSE):
	@test -n "$(ADDLICENSE_SHA256)" \
		|| { echo "No addlicense binary pinned for $(ADDLICENSE_PLATFORM)" >&2; exit 1; }
	mkdir -p $(dir $(ADDLICENSE))
	curl -fsSL -o $(dir $(ADDLICENSE))$(ADDLICENSE_ARCHIVE) \
		https://github.com/google/addlicense/releases/download/$(ADDLICENSE_VERSION)/$(ADDLICENSE_ARCHIVE)
	cd $(dir $(ADDLICENSE)) && echo "$(ADDLICENSE_SHA256)  $(ADDLICENSE_ARCHIVE)" | $(SHA256SUM) -c -
	tar -xzf $(dir $(ADDLICENSE))$(ADDLICENSE_ARCHIVE) -C $(dir $(ADDLICENSE)) addlicense
	rm $(dir $(ADDLICENSE))$(ADDLICENSE_ARCHIVE)

# addlicense checks the tracked files of the types it knows (Rust, TypeScript, TOML, YAML)
# for a licence header, and passes over the rest (Cargo.lock, Markdown, LICENSE).
# It does not recognise a Makefile, so it does not check this one.
license-check: $(ADDLICENSE) ## Check that each source file carries a licence header
	git ls-files -z$(if $(CRATE_ALONE), -- ':!web') | xargs -0 $(ADDLICENSE) -check -l mpl

# The page's package (`web/`), which needs Node 24. No script of a package it
# installs is run. The stamp is written once all are there, so that an install
# stopped part-way is made again.
WEB_INSTALLED := web/node_modules/.installed

$(WEB_INSTALLED): web/package.json web/package-lock.json
	npm --prefix web ci --ignore-scripts --no-audit --no-fund
	touch $@

web-check: $(WEB_INSTALLED) ## Check the page's package: its types, its build, its tests
	npm --prefix web run check

# In a Chromium of Playwright's, downloaded where there is none. After
# `web-check`, never beside it: each builds `web/dist` afresh.
web-browser-test: $(WEB_INSTALLED) | web-check ## Run the page package's browser tests, but those for a release
	npm --prefix web run browser-test -- --grep-invert @release

web-browser-test-all: $(WEB_INSTALLED) | web-check ## Before the page's package is published: run every one of its browser tests
	npm --prefix web run browser-test

web-spelling: ## Write how the crate spells what the page's package reads, for its tests
	WRITE_FROM_THE_CRATE=1 cargo test -p git-data-store --lib page_tests

# All that the job that can publish the crate runs (`release.yml`), so nothing of
# npm's, and nothing that a file in `web/` can fail: `make check` holds the two together.
check-crate: CRATE_ALONE := 1
check-crate: lint fmt-check license-check test ## Check the crate alone: lint, format check, licence headers, tests

check: lint fmt-check license-check test web-check web-browser-test ## Run all checks: the crate's, and the page's package's
