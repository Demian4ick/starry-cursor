PREFIX ?= $(HOME)/.local
CXX ?= c++
HYPR_CFLAGS = $(shell pkg-config --cflags hyprland)

.PHONY: all build bridge test test-gui install install-gui uninstall clean
all: build
build: bridge
	cargo build --release --locked

# Plugins depend on the exact compositor ABI, not just their own source timestamp.
bridge:
	mkdir -p build
	$(CXX) -std=c++26 -O2 -fPIC -shared -Wall -Wextra -Wno-unused-parameter $(HYPR_CFLAGS) plugin/bridge.cpp -o build/starry-bridge.so.tmp
	mv -f -- build/starry-bridge.so.tmp build/starry-bridge.so

test:
	cargo test --locked
	cargo clippy --all-targets --locked -- -D warnings
	python -m unittest discover -s tests -p 'test_gui_backend.py'

# Opens a private test window; requires an active Wayland session and grim.
test-gui:
	cargo build --release --locked
	python tests/gui_config.py
	python tests/gui_smoke.py

install: build install-gui
	install -Dm755 target/release/starry-cursor $(DESTDIR)$(PREFIX)/bin/starry-cursor
	install -Dm755 build/starry-bridge.so $(DESTDIR)$(PREFIX)/lib/starry-cursor/starry-bridge.so.new
	mv -f -- $(DESTDIR)$(PREFIX)/lib/starry-cursor/starry-bridge.so.new $(DESTDIR)$(PREFIX)/lib/starry-cursor/starry-bridge.so
	install -Dm644 config/config.toml $(DESTDIR)$(PREFIX)/share/starry-cursor/config.toml

# Update just the settings UI without rebuilding/restarting the cursor engine.
install-gui:
	install -Dm644 gui/starry_settings.py $(DESTDIR)$(PREFIX)/share/starry-cursor/gui/starry_settings.py
	install -Dm644 gui/backend.py $(DESTDIR)$(PREFIX)/share/starry-cursor/gui/backend.py
	install -Dm644 gui/style.css $(DESTDIR)$(PREFIX)/share/starry-cursor/gui/style.css
	install -Dm644 assets/starry-cursor.svg $(DESTDIR)$(PREFIX)/share/icons/hicolor/scalable/apps/starry-cursor.svg
	install -d $(DESTDIR)$(PREFIX)/share/applications
	sed 's|@EXEC@|$(PREFIX)/bin/starry-cursor|g' assets/io.github.starrycursor.Settings.desktop.in > $(DESTDIR)$(PREFIX)/share/applications/io.github.starrycursor.Settings.desktop

# Configuration is deliberately preserved. Stop the app before uninstalling.
uninstall:
	rm -f -- $(DESTDIR)$(PREFIX)/bin/starry-cursor
	rm -f -- $(DESTDIR)$(PREFIX)/lib/starry-cursor/starry-bridge.so
	rm -f -- $(DESTDIR)$(PREFIX)/share/starry-cursor/config.toml
	rm -f -- $(DESTDIR)$(PREFIX)/share/starry-cursor/gui/starry_settings.py
	rm -f -- $(DESTDIR)$(PREFIX)/share/starry-cursor/gui/backend.py
	rm -f -- $(DESTDIR)$(PREFIX)/share/starry-cursor/gui/style.css
	rm -f -- $(DESTDIR)$(PREFIX)/share/icons/hicolor/scalable/apps/starry-cursor.svg
	rm -f -- $(DESTDIR)$(PREFIX)/share/applications/io.github.starrycursor.Settings.desktop

clean:
	cargo clean
