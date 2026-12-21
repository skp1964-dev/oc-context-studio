PREFIX ?= $(HOME)/.local/bin
PLUGIN_DIR ?= $(HOME)/.local/share/ocstudio/plugins
DESKTOP_DIR ?= $(HOME)/.local/share/applications
ICON_DIR ?= $(HOME)/.local/share/icons/hicolor/scalable/apps
AUTOSTART_DIR ?= $(HOME)/.config/autostart
BASH_COMPLETION_DIR ?= $(HOME)/.local/share/bash-completion/completions
EXEC = $(PREFIX)/ocstudio
DEB_VERSION = $(shell dpkg-parsechangelog -S Version)
DEB_ARCH = $(shell dpkg --print-architecture)
DEB_PACKAGE = ../oc-context-studio_$(DEB_VERSION)_$(DEB_ARCH).deb

.PHONY: version version-check bump bump-major bump-minor bump-patch bump-revision tag tags tag-name untag retag release-push release release-check release-dispatch release-watch release-status release-verify ci-run ci-watch publish-npm fmt-check build install uninstall deb-apt-install deb-clean deb-rebuild deb-reinstall deb-uninstall install-desktop install-autostart install-completions uninstall-autostart test clean deb-pkg deb-install

build:
	cargo build --release

install: build
	install -Dm755 target/release/ocstudio-cli $(PREFIX)/ocstudio-cli
	install -Dm755 target/release/ocstudio $(PREFIX)/ocstudio
	install -d $(BASH_COMPLETION_DIR)
	printf '%s\n' 'source <(COMPLETE=bash $(PREFIX)/ocstudio-cli)' > $(BASH_COMPLETION_DIR)/ocstudio-cli
	install -d $(PLUGIN_DIR)
	# Remove the former Rune plugin path so it is not loaded alongside Desktop.
	rm -rf $(PLUGIN_DIR)/opencode $(PLUGIN_DIR)/desktop $(PLUGIN_DIR)/rune
	cp -r plugins/ocstudio $(PLUGIN_DIR)/
	@echo "installed to $(PREFIX); plugins to $(PLUGIN_DIR); bash completion enabled"
	@if test -x "$(PREFIX)/ocs"; then echo "note: old CLI path $(PREFIX)/ocs remains; remove it only if it is an OC Context Studio binary (cscope also uses ocs)"; fi

# Remove only the files `make install`/`install-desktop`/`install-autostart`
# put down. Profiles and config under ~/.config/ocstudio are never touched.
uninstall:
	rm -f $(PREFIX)/ocstudio $(PREFIX)/ocstudio-cli
	rm -f $(BASH_COMPLETION_DIR)/ocstudio-cli
	rm -rf $(PLUGIN_DIR)/ocstudio
	rm -f $(DESKTOP_DIR)/ocstudio.desktop $(ICON_DIR)/ocstudio.svg
	rm -f $(AUTOSTART_DIR)/ocstudio.desktop
	@echo "uninstalled from $(PREFIX); user data in ~/.config/ocstudio kept"

# Menu entry + icon.
install-desktop:
	install -Dm644 packaging/ocstudio.svg $(ICON_DIR)/ocstudio.svg
	install -d $(DESKTOP_DIR)
	sed 's|@EXEC@|$(EXEC)|' packaging/ocstudio.desktop.in > $(DESKTOP_DIR)/ocstudio.desktop
	chmod 644 $(DESKTOP_DIR)/ocstudio.desktop
	-update-desktop-database $(DESKTOP_DIR) 2>/dev/null || true
	-gtk-update-icon-cache -f -t $(HOME)/.local/share/icons/hicolor 2>/dev/null || true
	@echo "menu entry: $(DESKTOP_DIR)/ocstudio.desktop"

# Bash completion for ocstudio-cli (start a new shell to pick it up).
install-completions:
	install -d $(BASH_COMPLETION_DIR)
	printf '%s\n' 'source <(COMPLETE=bash $(PREFIX)/ocstudio-cli)' > $(BASH_COMPLETION_DIR)/ocstudio-cli
	@echo "bash completion: $(BASH_COMPLETION_DIR)/ocstudio-cli"

# Menu entry + start on login.
install-autostart: install-desktop
	install -d $(AUTOSTART_DIR)
	sed 's|@EXEC@|$(EXEC)|' packaging/ocstudio-autostart.desktop.in > $(AUTOSTART_DIR)/ocstudio.desktop
	chmod 644 $(AUTOSTART_DIR)/ocstudio.desktop
	@echo "autostart: $(AUTOSTART_DIR)/ocstudio.desktop"

uninstall-autostart:
	rm -f $(AUTOSTART_DIR)/ocstudio.desktop
	@echo "autostart removed"

test:
	cargo test

clean:
	cargo clean

# Build the Debian binary package in the parent directory.
deb-pkg:
	dpkg-buildpackage -us -uc -b -d

# Remove Debian build products for the current version (debian/rules clean
# also runs `cargo clean`, so the next build is a cold one).
deb-clean:
	fakeroot debian/rules clean
	rm -f ../oc-context-studio_$(DEB_VERSION)_*.deb ../oc-context-studio_$(DEB_VERSION)_*.buildinfo ../oc-context-studio_$(DEB_VERSION)_*.changes

# Clean, then build the package from scratch.
deb-rebuild: deb-clean deb-pkg

# Install the already-built package for the current version (no build).
# REINSTALL=1 adds --reinstall.
deb-apt-install:
	@test -f "$(DEB_PACKAGE)" || { echo "package not found: $(DEB_PACKAGE) (run: make deb-pkg)" >&2; exit 1; }
	sudo apt install $(if $(REINSTALL),--reinstall) "$(DEB_PACKAGE)"

# Build (if needed), then install/upgrade from the matching local package.
deb-install: deb-pkg deb-apt-install

# Clean rebuild, then reinstall the same version.
deb-reinstall: deb-rebuild
	$(MAKE) deb-apt-install REINSTALL=1

deb-uninstall:
	sudo apt remove oc-context-studio

# --- Version / tag / release lifecycle (scripts/release.sh) -----------------
# BUMP = major|minor|patch|revision|X.Y.Z   MSG = changelog / tag message
# Add DRY=1 to preview, YES=1 to skip confirmation prompts.
RELEASE = scripts/release.sh $(if $(DRY),--dry-run) $(if $(YES),--yes)
MSGARG = $(if $(MSG),-m "$(MSG)")

version:
	@$(RELEASE) show

version-check:
	@$(RELEASE) check $(TAG)

bump:
	@test -n "$(BUMP)" || { echo "usage: make bump BUMP=major|minor|patch|revision|X.Y.Z MSG='...'" >&2; exit 2; }
	$(RELEASE) bump $(BUMP) $(MSGARG)

bump-major bump-minor bump-patch bump-revision:
	$(RELEASE) bump $(patsubst bump-%,%,$@) $(MSGARG)

tag:
	$(RELEASE) tag $(MSGARG)

tags:
	@$(RELEASE) tags

tag-name:
	@test -n "$(NAME)" || { echo "usage: make tag-name NAME=... [REF=...] [MSG=...]" >&2; exit 2; }
	$(RELEASE) tag-name $(NAME) $(REF) $(MSGARG)

untag:
	@test -n "$(NAME)" || { echo "usage: make untag NAME=... [REMOTE=1]" >&2; exit 2; }
	$(RELEASE) untag $(NAME) $(if $(REMOTE),--remote)

retag:
	$(RELEASE) retag --force $(MSGARG)

release-push:
	$(RELEASE) push

# Bump, commit, tag and push in one step; the tag push triggers the Release workflow.
release: release-check
	@test -n "$(BUMP)" -a -n "$(MSG)" || { echo "usage: make release BUMP=patch|minor|major|X.Y.Z MSG='...' [NO_PUSH=1] [DRY=1] [YES=1]" >&2; exit 2; }
	$(RELEASE) release $(BUMP) $(MSGARG) $(if $(NO_PUSH),--no-push)

fmt-check:
	cargo fmt --all -- --check

# The CI quality gate, locally.
release-check: fmt-check version-check
	cargo clippy --workspace --all-targets --locked -- -D warnings
	cargo test --workspace --locked

release-dispatch:
	$(RELEASE) dispatch $(TAG)

release-watch:
	$(RELEASE) watch

release-status:
	@$(RELEASE) status

# Post-release check: tag, GitHub release assets, npm visibility (polls up to TIMEOUT, default 600s).
release-verify:
	$(RELEASE) verify $(TAG) $(if $(TIMEOUT),--timeout $(TIMEOUT))

ci-run:
	$(RELEASE) ci $(REF)

ci-watch:
	$(RELEASE) watch ci.yml

publish-npm:
	$(RELEASE) npm
