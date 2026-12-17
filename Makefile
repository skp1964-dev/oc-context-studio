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

.PHONY: build install install-desktop install-autostart install-completions uninstall-autostart test clean deb-pkg deb-install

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
	cp -r plugins/opencode plugins/desktop $(PLUGIN_DIR)/
	@echo "installed to $(PREFIX); plugins to $(PLUGIN_DIR); bash completion enabled"
	@if test -x "$(PREFIX)/ocs"; then echo "note: old CLI path $(PREFIX)/ocs remains; remove it only if it is an OC Context Studio binary (cscope also uses ocs)"; fi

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

# Rebuild, then reinstall/upgrade from the matching local package.
deb-install: deb-pkg
	sudo apt install --reinstall "$(DEB_PACKAGE)"
