PREFIX ?= $(HOME)/.local/bin
DESKTOP_DIR ?= $(HOME)/.local/share/applications
ICON_DIR ?= $(HOME)/.local/share/icons/hicolor/scalable/apps
AUTOSTART_DIR ?= $(HOME)/.config/autostart
EXEC = $(PREFIX)/ocstudio

.PHONY: build install install-desktop install-autostart uninstall-autostart test clean

build:
	cargo build --release

install: build
	install -Dm755 target/release/ocs $(PREFIX)/ocs
	install -Dm755 target/release/ocstudio $(PREFIX)/ocstudio
	@echo "installed to $(PREFIX)"

# Menu entry + icon.
install-desktop:
	install -Dm644 packaging/ocstudio.svg $(ICON_DIR)/ocstudio.svg
	install -d $(DESKTOP_DIR)
	sed 's|@EXEC@|$(EXEC)|' packaging/ocstudio.desktop.in > $(DESKTOP_DIR)/ocstudio.desktop
	chmod 644 $(DESKTOP_DIR)/ocstudio.desktop
	-update-desktop-database $(DESKTOP_DIR) 2>/dev/null || true
	-gtk-update-icon-cache -f -t $(HOME)/.local/share/icons/hicolor 2>/dev/null || true
	@echo "menu entry: $(DESKTOP_DIR)/ocstudio.desktop"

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
