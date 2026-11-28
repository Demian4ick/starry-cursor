#!/usr/bin/env python3
"""Native GTK4 settings window. The preview uses the real system GPU overlay."""
import argparse
import copy
from concurrent.futures import ThreadPoolExecutor
import os
from pathlib import Path
import re
import sys

try:
    import gi
    gi.require_version("Gtk", "4.0")
    gi.require_version("Gdk", "4.0")
    from gi.repository import Gdk, Gio, GLib, Gtk
    import cairo
except (ImportError, ValueError) as error:
    raise SystemExit(f"Для GUI нужны python-gobject, gtk4 и python-cairo: {error}") from error

if Gtk.get_minor_version() < 10:
    raise SystemExit("Для окна настроек Starry Cursor нужен GTK 4.10 или новее")

from backend import Backend, EFFECTS, PRESETS, USER_PRESET_PREFIX, custom_changes, palette, preset_changes

HERE = Path(__file__).resolve().parent

# key, label, minimum, maximum, step, decimals, suffix, tooltip
APPEARANCE = [
    ("particle_count", "Интенсивность", 0, 600, 1, 0, " /с", "Базовая интенсивность генерации при движении"),
    ("particle_size", "Размер звёзд", 1, 40, 0.5, 1, " px", "Радиус в логических пикселях"),
    ("lifetime", "Время жизни", 0.1, 5, 0.05, 2, " с", "Базовая длительность жизни частиц"),
    ("glow_intensity", "Свечение", 0, 3, 0.05, 2, "", "Мягкий ореол; 0 полностью отключает его"),
]
MOTION = [
    ("gravity", "Гравитация", -500, 1500, 5, 0, " px/с²", "Положительное значение — падение вниз"),
    ("rotation_speed", "Вращение", 0, 12, 0.1, 1, " рад/с", "Разброс скорости вращения звёзд"),
    ("trail_length", "Длина кометы", 0.05, 1.5, 0.01, 2, " с", "Время, за которое растворяется кометный шлейф"),
    ("mouse_speed_influence", "Реакция на скорость", 0, 3, 0.05, 2, "", "Влияние движения мыши на интенсивность следа"),
]
SYSTEM = [
    ("max_particles", "Лимит частиц", 16, 10000, 1, 0, "", "Жёсткое ограничение пула: меньше — легче для GPU"),
    ("fps_limit", "Частота кадров", 15, 240, 1, 0, " FPS", "Верхняя граница; также ограничена частотой монитора"),
]


def label(text, css=None, xalign=0):
    widget = Gtk.Label(label=text, xalign=xalign)
    if css:
        for name in css.split():
            widget.add_css_class(name)
    return widget


def box(vertical=False, spacing=0, css=None):
    widget = Gtk.Box(orientation=Gtk.Orientation.VERTICAL if vertical else Gtk.Orientation.HORIZONTAL, spacing=spacing)
    if css:
        widget.add_css_class(css)
    return widget


def margins(widget, value):
    widget.set_margin_top(value)
    widget.set_margin_bottom(value)
    widget.set_margin_start(value)
    widget.set_margin_end(value)
    return widget


class SettingsWindow(Gtk.ApplicationWindow):
    def __init__(self, application, backend):
        super().__init__(application=application, title="Starry Cursor — Настройки")
        self.backend = backend
        self.executor = ThreadPoolExecutor(max_workers=2, thread_name_prefix="starry-settings")
        self.closed = False
        self.syncing = False
        self.snapshot_data = None
        self.current = None
        self.pending = {}
        self.saving = False
        self.close_after_save = False
        self.save_source = 0
        self.refresh_source = 0
        self.monitor = None
        self.daemon = None
        self.status_busy = False
        self.engine_busy = False
        self.failed = False
        self.window_style_started = False
        self.window_style_source = 0
        self.window_style_attempts = 0
        self.compositor_styled = False
        self.preset_buttons = {}
        self.saved_preset_buttons = {}
        self.last_user_preset = ""
        self.effect_buttons = {}
        self.scales = {}
        self.value_labels = {}
        self.integer_keys = {"max_particles", "fps_limit"}
        self.add_css_class("starry-window")
        self.set_default_size(920, 720)
        self.set_size_request(760, 580)
        self.connect("close-request", self.on_close)
        self.connect("map", self.on_map)
        self.build()
        self.submit(self.backend.snapshot, self.on_snapshot)
        self.status_source = GLib.timeout_add_seconds(2, self.poll_status)
        self.poll_status()

    def on_map(self, _window):
        if self.window_style_started or not os.environ.get("HYPRLAND_INSTANCE_SIGNATURE"):
            return
        self.window_style_started = True
        self.window_style_source = GLib.timeout_add(100, self.style_surface)

    def style_surface(self):
        self.window_style_source = 0
        self.window_style_attempts += 1

        def done(styled, error):
            if styled:
                self.compositor_styled = True
            elif not error and self.window_style_attempts < 5:
                self.window_style_source = GLib.timeout_add(150, self.style_surface)
            else:
                print(f"Starry Cursor: непрозрачность окна не применена: {error or 'окно не найдено'}", file=sys.stderr)

        application_id = self.get_application().get_application_id()
        self.submit(lambda: self.backend.style_window(os.getpid(), application_id), done)
        return GLib.SOURCE_REMOVE

    def submit(self, work, done):
        future = self.executor.submit(work)

        def completed(result):
            try:
                value, error = result.result(), None
            except Exception as exception:
                value, error = None, str(exception)

            def deliver():
                if not self.closed:
                    done(value, error)
                return GLib.SOURCE_REMOVE

            GLib.idle_add(deliver)

        future.add_done_callback(completed)

    def build(self):
        root = box(vertical=True)
        self.set_child(root)
        header = box(spacing=0, css="app-header")
        header.append(label("Starry Cursor", "brand"))
        spacer = box()
        spacer.set_hexpand(True)
        header.append(spacer)
        header.append(label("Включено"))
        self.master = Gtk.Switch()
        self.master.set_name("effects-enabled")
        self.master.set_valign(Gtk.Align.CENTER)
        self.master.set_margin_start(16)
        self.master.connect("notify::active", self.on_master)
        self.master.set_sensitive(False)
        header.append(self.master)
        close = Gtk.Button(label="×")
        close.add_css_class("quiet")
        close.add_css_class("icon-button")
        close.set_margin_start(20)
        close.set_valign(Gtk.Align.CENTER)
        close.set_tooltip_text("Закрыть настройки (эффекты продолжат работать)")
        close.connect("clicked", lambda _b: self.close())
        header.append(close)
        handle = Gtk.WindowHandle()
        handle.set_child(header)
        root.append(handle)

        body = box()
        body.set_vexpand(True)
        sidebar_scroll = Gtk.ScrolledWindow()
        sidebar_scroll.set_policy(Gtk.PolicyType.NEVER, Gtk.PolicyType.AUTOMATIC)
        sidebar_scroll.set_size_request(180, -1)
        sidebar = box(vertical=True, spacing=4, css="sidebar")
        sidebar_scroll.set_child(sidebar)
        preset_heading = label("Пресет", "section-title")
        preset_heading.set_margin_bottom(10)
        sidebar.append(preset_heading)
        for name, title, subtitle, _icon in PRESETS:
            button = Gtk.Button()
            button.add_css_class("preset")
            button.add_css_class(name)
            button.set_name(f"preset-{name}")
            button.set_child(label(title, "preset-title"))
            button.set_tooltip_text(subtitle)
            button.connect("clicked", lambda _b, n=name: self.choose_preset(n))
            sidebar.append(button)
            self.preset_buttons[name] = button
        self.preset_buttons["custom"].set_tooltip_text("Ручные настройки. Правка параметров сохраняет текущий стиль в Custom.")
        saved_heading = label("Мои пресеты", "section-title")
        saved_heading.set_margin_top(20)
        sidebar.append(saved_heading)
        self.save_preset_button = Gtk.Button(label="+ Сохранить как…")
        self.save_preset_button.set_name("save-user-preset")
        self.save_preset_button.set_tooltip_text("Сохранить текущий стиль, FPS и лимит частиц под своим именем")
        self.save_preset_button.set_sensitive(False)
        self.save_preset_button.connect("clicked", lambda _b: self.prompt_preset_name())
        sidebar.append(self.save_preset_button)
        self.preset_search = Gtk.SearchEntry(placeholder_text="Поиск пресета")
        self.preset_search.set_name("search-user-presets")
        self.preset_search.set_max_width_chars(18)
        self.preset_search.connect("search-changed", lambda _e: self.filter_saved_presets())
        sidebar.append(self.preset_search)
        self.saved_preset_box = box(vertical=True, spacing=4)
        saved_scroll = Gtk.ScrolledWindow()
        saved_scroll.set_policy(Gtk.PolicyType.NEVER, Gtk.PolicyType.AUTOMATIC)
        saved_scroll.set_propagate_natural_height(True)
        saved_scroll.set_max_content_height(180)
        saved_scroll.set_child(self.saved_preset_box)
        sidebar.append(saved_scroll)
        self.empty_presets = label("Пока нет сохранённых", "muted small")
        self.empty_presets.set_wrap(True)
        sidebar.append(self.empty_presets)
        actions = box(spacing=4)
        self.rename_preset_button = Gtk.Button(label="Имя…")
        self.rename_preset_button.set_name("rename-user-preset")
        self.rename_preset_button.set_tooltip_text("Переименовать выбранный свой пресет")
        self.rename_preset_button.connect("clicked", lambda _b: self.prompt_preset_name(rename=True))
        self.delete_preset_button = Gtk.Button(label="Удалить…")
        self.delete_preset_button.set_name("delete-user-preset")
        self.delete_preset_button.connect("clicked", self.confirm_delete_preset)
        actions.append(self.rename_preset_button)
        actions.append(self.delete_preset_button)
        sidebar.append(actions)
        stretch = box()
        stretch.set_vexpand(True)
        sidebar.append(stretch)
        sidebar.append(Gtk.Separator())
        engine_row = box(spacing=8)
        self.status_dot = label("●", "status-dot stopped")
        self.engine_label = label("Подключение…", "engine-title")
        engine_row.append(self.status_dot)
        engine_row.append(self.engine_label)
        sidebar.append(engine_row)
        self.engine_detail = label("Подключение к Hyprland", "muted small")
        self.engine_detail.set_wrap(True)
        self.engine_detail.set_max_width_chars(20)
        sidebar.append(self.engine_detail)
        self.engine_button = Gtk.Button(label="Запустить")
        self.engine_button.set_name("engine-control")
        self.engine_button.connect("clicked", self.control_engine)
        self.engine_button.set_sensitive(False)
        sidebar.append(self.engine_button)
        body.append(sidebar_scroll)

        scroll = Gtk.ScrolledWindow()
        scroll.set_policy(Gtk.PolicyType.NEVER, Gtk.PolicyType.AUTOMATIC)
        scroll.set_hexpand(True)
        self.content = margins(box(vertical=True, spacing=16), 20)
        self.content.set_sensitive(False)
        scroll.set_child(self.content)
        preview = Gtk.Overlay()
        preview.add_css_class("preview")
        self.canvas = Gtk.DrawingArea()
        self.canvas.set_content_height(128)
        self.canvas.set_draw_func(self.draw_preview)
        preview.set_child(self.canvas)
        overlay = margins(box(vertical=True), 12)
        top = box(spacing=8)
        top.append(label("Предпросмотр", "muted small"))
        filler = box()
        filler.set_hexpand(True)
        top.append(filler)
        self.live_badge = label("Остановлен", "live-badge offline")
        top.append(self.live_badge)
        overlay.append(top)
        gap = box()
        gap.set_vexpand(True)
        overlay.append(gap)
        self.preview_title = label("Двигайте курсор здесь", "preview-title", 0.5)
        overlay.append(self.preview_title)
        self.preview_hint = label("Клик — вспышка", "preview-hint", 0.5)
        self.preview_hint.set_margin_top(7)
        overlay.append(self.preview_hint)
        gap2 = box()
        gap2.set_vexpand(True)
        overlay.append(gap2)
        # Text must not steal input from the actual preview canvas.
        overlay.set_can_target(False)
        preview.add_overlay(overlay)
        self.content.append(preview)

        self.content.append(label("Эффекты", "section-title"))
        effects_grid = Gtk.Grid(column_spacing=8, row_spacing=8)
        for i, (name, title, tooltip) in enumerate(EFFECTS):
            button = Gtk.CheckButton(label=title)
            button.set_hexpand(True)
            button.add_css_class("effect-toggle")
            button.set_tooltip_text(tooltip)
            button.set_name(f"effect-{name}")
            button.connect("toggled", self.on_effect, name)
            effects_grid.attach(button, i % 3, i // 3, 1, 1)
            self.effect_buttons[name] = button
        self.content.append(effects_grid)

        stack = Gtk.Stack()
        stack.set_transition_type(Gtk.StackTransitionType.NONE)
        switcher = Gtk.StackSwitcher(stack=stack)
        switcher.add_css_class("tab-switcher")
        switcher.set_halign(Gtk.Align.FILL)
        self.content.append(switcher)
        appearance = self.parameter_page(APPEARANCE)
        palette_header = box(spacing=8)
        palette_title = label("Цвета", "section-title")
        palette_title.set_hexpand(True)
        palette_header.append(palette_title)
        self.add_color_button = Gtk.Button(label="+ Цвет")
        self.add_color_button.set_tooltip_text("Добавить цвет в палитру (до 16)")
        self.add_color_button.connect("clicked", self.add_color)
        palette_header.append(self.add_color_button)
        appearance.append(palette_header)
        self.palette_box = Gtk.FlowBox()
        self.palette_box.set_selection_mode(Gtk.SelectionMode.NONE)
        self.palette_box.set_column_spacing(8)
        self.palette_box.set_row_spacing(8)
        self.palette_box.set_max_children_per_line(4)
        self.palette_box.set_min_children_per_line(2)
        self.palette_box.set_homogeneous(True)
        appearance.append(self.palette_box)
        motion = self.parameter_page(MOTION)
        motion_note = label("Гравитация: Falling Stars и Click Burst.", "muted small")
        motion_note.set_wrap(True)
        motion_note.set_max_width_chars(65)
        motion.append(motion_note)
        system = self.parameter_page(SYSTEM)
        system_note = label("В покое рендеринг останавливается.", "muted small")
        system_note.set_wrap(True)
        system_note.set_max_width_chars(65)
        system.append(system_note)
        stack.add_titled(appearance, "appearance", "Вид")
        stack.add_titled(motion, "motion", "Движение")
        stack.add_titled(system, "system", "Нагрузка")
        stack.set_vhomogeneous(False)
        self.content.append(stack)
        body.append(scroll)
        root.append(body)

        footer = box(spacing=12, css="footer")
        self.save_label = label("Чтение конфигурации…", "save-note")
        self.save_label.set_hexpand(True)
        self.save_label.set_ellipsize(3)
        self.save_label.set_max_width_chars(75)
        footer.append(self.save_label)
        refresh = Gtk.Button(label="Перечитать")
        refresh.add_css_class("quiet")
        refresh.set_tooltip_text("Перечитать настройки с диска")
        refresh.connect("clicked", self.manual_refresh)
        footer.append(refresh)
        self.file_button = Gtk.Button(label="Файл")
        self.file_button.add_css_class("quiet")
        self.file_button.set_tooltip_text("Открыть config.toml в редакторе")
        self.file_button.connect("clicked", self.open_config)
        footer.append(self.file_button)
        self.reset_button = Gtk.Button(label="Сбросить")
        self.reset_button.set_name("reset-settings")
        self.reset_button.connect("clicked", self.confirm_reset)
        self.reset_button.set_sensitive(False)
        footer.append(self.reset_button)
        root.append(footer)

    def parameter_page(self, definitions):
        page = box(vertical=True, spacing=16)
        grid = Gtk.Grid(column_spacing=12, row_spacing=12)
        grid.set_column_homogeneous(True)
        for i, (key, title, low, high, step, decimals, suffix, tooltip) in enumerate(definitions):
            card = box(vertical=True, css="param")
            row = box(spacing=8)
            text = label(title, "param-title")
            text.set_hexpand(True)
            row.append(text)
            value = label("—", "param-value", 1)
            row.append(value)
            card.append(row)
            scale = Gtk.Scale.new_with_range(Gtk.Orientation.HORIZONTAL, low, high, step)
            scale.set_draw_value(False)
            scale.set_hexpand(True)
            scale.set_name(key)
            scale.set_tooltip_text(tooltip)
            scale.set_digits(decimals)
            scale.connect("value-changed", self.on_scale, key, decimals, suffix)
            self.scales[key] = scale
            self.value_labels[key] = (value, decimals, suffix)
            card.append(scale)
            grid.attach(card, i % 2, i // 2, 1, 1)
        page.append(grid)
        return page

    def draw_preview(self, _area, cr, width, height):
        # Plain black; the system overlay, not a decorative canvas, draws particles.
        cr.set_source_rgb(0, 0, 0)
        cr.paint()

    def note(self, text, error=False):
        self.save_label.set_text(text)
        self.save_label.set_tooltip_text(text)
        if error:
            self.save_label.add_css_class("error")
        else:
            self.save_label.remove_css_class("error")

    def on_snapshot(self, data, error):
        if error:
            self.note(error, True)
            return
        if self.pending or self.saving:
            return
        if self.snapshot_data and self.snapshot_data["revision"] == data["revision"]:
            return
        self.snapshot_data = data
        self.current = copy.deepcopy(data["resolved"])
        self.failed = False
        self.sync_controls()
        self.note("Сохранено")
        self.file_button.set_tooltip_text(f"Открыть {data['path']}")
        if self.monitor is None:
            directory = Gio.File.new_for_path(str(Path(data["path"]).parent))
            self.monitor = directory.monitor_directory(Gio.FileMonitorFlags.NONE, None)
            self.monitor.connect("changed", self.file_changed)

    def sync_controls(self):
        self.syncing = True
        self.master.set_sensitive(True)
        self.master.set_active(self.current["enabled"])
        for name, button in self.effect_buttons.items():
            button.set_active(name in self.current["effects"])
        for key, scale in self.scales.items():
            scale.set_value(self.current[key])
            value, decimals, suffix = self.value_labels[key]
            value.set_text(f"{self.current[key]:.{decimals}f}{suffix}")
        self.syncing = False
        self.rebuild_saved_presets()
        self.mark_preset()
        self.rebuild_palette()
        self.content.set_sensitive(True)
        self.reset_button.set_sensitive(True)
        self.update_engine_view()

    def mark_preset(self):
        if self.current:
            for name, button in {**self.preset_buttons, **self.saved_preset_buttons}.items():
                if name == self.current["preset"]:
                    button.add_css_class("selected")
                else:
                    button.remove_css_class("selected")
            selected = self.current["preset"].startswith(USER_PRESET_PREFIX)
            self.rename_preset_button.set_sensitive(selected and not self.saving)
            self.delete_preset_button.set_sensitive(selected and not self.saving)
            self.save_preset_button.set_sensitive(not self.saving)

    def rebuild_saved_presets(self):
        child = self.saved_preset_box.get_first_child()
        while child:
            following = child.get_next_sibling()
            self.saved_preset_box.remove(child)
            child = following
        self.saved_preset_buttons.clear()
        names = self.snapshot_data["file"].get("saved_presets", {})
        for name in sorted(names, key=str.casefold):
            key = USER_PRESET_PREFIX + name
            button = Gtk.Button()
            button.add_css_class("preset")
            title = label(name, "preset-title")
            title.set_ellipsize(3)
            title.set_max_width_chars(18)
            button.set_child(title)
            button.set_tooltip_text(name)
            button.connect("clicked", lambda _b, n=key: self.choose_preset(n))
            self.saved_preset_box.append(button)
            self.saved_preset_buttons[key] = button
        self.filter_saved_presets()

    def filter_saved_presets(self):
        query = self.preset_search.get_text().strip().casefold()
        visible = 0
        for key, button in self.saved_preset_buttons.items():
            match = query in key[len(USER_PRESET_PREFIX):].casefold()
            button.set_visible(match)
            visible += int(match)
        self.empty_presets.set_text("Ничего не найдено" if self.saved_preset_buttons else "Пока нет сохранённых")
        self.empty_presets.set_visible(visible == 0)

    def selected_user_preset(self):
        if self.current and self.current["preset"].startswith(USER_PRESET_PREFIX):
            return self.current["preset"][len(USER_PRESET_PREFIX):]
        return None

    def prompt_preset_name(self, rename=False):
        if not self.current or self.saving:
            return
        selected = self.selected_user_preset()
        if rename and selected is None:
            return
        dialog = Gtk.Dialog(title="Переименовать пресет" if rename else "Сохранить свой пресет",
                            transient_for=self, modal=True)
        dialog.add_css_class("starry-window")
        dialog.add_button("Отмена", Gtk.ResponseType.CANCEL)
        dialog.add_button("Переименовать" if rename else "Сохранить", Gtk.ResponseType.ACCEPT)
        dialog.set_default_response(Gtk.ResponseType.ACCEPT)
        content = margins(dialog.get_content_area(), 20)
        content.set_spacing(12)
        content.append(label("Имя пресета", "section-title"))
        entry = Gtk.Entry(text=selected or self.last_user_preset)
        entry.set_name("user-preset-name")
        entry.set_max_length(64)
        entry.set_width_chars(28)
        entry.set_activates_default(True)
        content.append(entry)
        detail = label("Встроенные пресеты не изменяются. Сохраняются эффекты, цвета, физика, FPS и лимит частиц.", "muted small")
        detail.set_wrap(True)
        detail.set_max_width_chars(42)
        content.append(detail)

        def validate(_entry=None):
            name = entry.get_text().strip()
            valid = bool(name) and not any(ord(c) < 32 or 127 <= ord(c) <= 159 for c in name)
            dialog.set_response_sensitive(Gtk.ResponseType.ACCEPT, valid)

        def respond(_dialog, response):
            name = entry.get_text().strip()
            dialog.destroy()
            if response != Gtk.ResponseType.ACCEPT or self.closed:
                return
            if rename:
                self.mutate_saved_preset({"action": "rename", "name": selected, "new_name": name})
            elif name in self.snapshot_data["file"].get("saved_presets", {}):
                self.confirm(f"Перезаписать «{name}»?", "Сохранённый стиль будет заменён текущими настройками.",
                             "Перезаписать", lambda: self.mutate_saved_preset({"action": "save", "name": name, "overwrite": True}))
            else:
                self.mutate_saved_preset({"action": "save", "name": name})

        entry.connect("changed", validate)
        dialog.connect("response", respond)
        validate()
        dialog.present()

    def confirm_delete_preset(self, _button):
        name = self.selected_user_preset()
        if name is None or self.saving:
            return
        self.confirm(f"Удалить «{name}»?", "Пресет исчезнет из списка. Его текущий вид останется в Custom; остальные пресеты не изменятся.",
                     "Удалить", lambda: self.mutate_saved_preset({"action": "delete", "name": name}))

    def mutate_saved_preset(self, action):
        if self.saving or not self.current:
            return
        if self.save_source:
            GLib.source_remove(self.save_source)
            self.save_source = 0
        changes, self.pending = self.pending, {}
        revision = self.snapshot_data["revision"]
        self.saving = True
        self.content.set_sensitive(False)
        self.master.set_sensitive(False)
        self.mark_preset()
        self.note("Сохраняем пресеты…")

        def done(data, error):
            self.saving = False
            if error:
                self.pending = dict(changes, **self.pending)
                self.failed = bool(self.pending)
                self.close_after_save = False
                self.content.set_sensitive(True)
                self.master.set_sensitive(True)
                self.mark_preset()
                self.note(error + " · нажмите «Перечитать»", True)
                return
            self.last_user_preset = action.get("new_name", action["name"]) if action["action"] != "delete" else ""
            self.snapshot_data = None
            self.on_snapshot(data, None)
            if self.close_after_save:
                self.finish_close()

        self.submit(lambda: self.backend.update(revision, changes, preset_action=action), done)

    def on_master(self, widget, _property):
        if not self.syncing and self.current:
            self.change({"enabled": widget.get_active()})

    def on_effect(self, button, name):
        if self.syncing or not self.current:
            return
        effects = list(self.current["effects"])
        if button.get_active() and name not in effects:
            effects.append(name)
        elif not button.get_active() and name in effects:
            effects.remove(name)
        self.change({"effects": effects})

    def on_scale(self, scale, key, decimals, suffix):
        value = round(scale.get_value(), decimals)
        if key in self.integer_keys:
            value = int(value)
        self.value_labels[key][0].set_text(f"{value:.{decimals}f}{suffix}")
        if not self.syncing and self.current:
            self.change({key: value})

    def change(self, changes):
        if not self.current:
            return
        changes = custom_changes(self.current, changes)
        self.pending.update(changes)
        self.current.update(changes)
        self.mark_preset()
        self.update_engine_view()
        self.note("Изменения…")
        self.failed = False
        if self.save_source:
            GLib.source_remove(self.save_source)
        self.save_source = GLib.timeout_add(180, self.save_pending)

    def choose_preset(self, name):
        if not self.current or self.saving:
            return
        changes = preset_changes(self.current, name)
        if name.startswith(USER_PRESET_PREFIX):
            self.last_user_preset = name[len(USER_PRESET_PREFIX):]
        self.pending.update(changes)
        # Resolve in Rust first. Freeze briefly so sliders never display stale preset values.
        self.content.set_sensitive(False)
        self.master.set_sensitive(False)
        self.save_pending(full_refresh=True)

    def save_pending(self, full_refresh=False):
        if self.save_source:
            GLib.source_remove(self.save_source)
            self.save_source = 0
        if self.saving or not self.pending:
            return GLib.SOURCE_REMOVE
        changes, self.pending = self.pending, {}
        self.saving = True
        self.note("Сохраняем…")
        revision = self.snapshot_data["revision"]

        def done(data, error):
            self.saving = False
            if error:
                self.pending = dict(changes, **self.pending)
                self.failed = True
                self.close_after_save = False
                self.content.set_sensitive(True)
                self.master.set_sensitive(True)
                self.note(error + " · нажмите «Перечитать»", True)
                return
            self.snapshot_data = data
            if not self.pending:
                self.current = copy.deepcopy(data["resolved"])
                if full_refresh:
                    self.sync_controls()
                else:
                    self.mark_preset()
                self.note("Сохранено")
                if self.close_after_save:
                    self.finish_close()
            else:
                self.save_pending()

        self.submit(lambda: self.backend.update(revision, changes), done)
        return GLib.SOURCE_REMOVE

    def rebuild_palette(self):
        child = self.palette_box.get_first_child()
        while child:
            following = child.get_next_sibling()
            self.palette_box.remove(child)
            child = following
        colors = palette(self.current)
        for i, color in enumerate(colors):
            cell = box(vertical=True, spacing=6, css="swatch")
            row = box(spacing=5)
            dialog = Gtk.ColorDialog(title="Цвет свечения", modal=True, with_alpha=False)
            picker = Gtk.ColorDialogButton(dialog=dialog)
            rgba = Gdk.RGBA()
            rgba.parse(color)
            picker.set_rgba(rgba)
            picker.set_hexpand(True)
            row.append(picker)
            remove = Gtk.Button(label="×")
            remove.add_css_class("quiet")
            remove.add_css_class("remove-color")
            remove.set_tooltip_text("Убрать цвет")
            remove.set_sensitive(len(colors) > 1)
            remove.connect("clicked", self.remove_color, i)
            row.append(remove)
            cell.append(row)
            entry = Gtk.Entry(text=color)
            entry.set_width_chars(8)
            entry.set_max_width_chars(8)
            entry.set_max_length(7)
            entry.set_tooltip_text("Цвет в формате #RRGGBB")
            entry.set_name(f"color-{i}")
            entry.connect("changed", self.hex_changed, i, picker)
            picker.connect("notify::rgba", self.color_selected, i, entry)
            cell.append(entry)
            self.palette_box.append(cell)
        self.add_color_button.set_sensitive(len(colors) < 16)

    def hex_changed(self, entry, index, picker):
        if self.syncing or entry.get_root() is None:
            return
        color = entry.get_text().upper()
        if not re.fullmatch(r"#[0-9A-F]{6}", color):
            entry.add_css_class("error")
            return
        entry.remove_css_class("error")
        rgba = Gdk.RGBA()
        rgba.parse(color)
        self.syncing = True
        picker.set_rgba(rgba)
        self.syncing = False
        colors = palette(self.current)
        colors[index] = color
        self.change({"colors": colors})

    def color_selected(self, picker, _property, index, entry):
        if self.syncing or picker.get_root() is None:
            return
        rgba = picker.get_rgba()
        color = "#" + "".join(f"{round(c * 255):02X}" for c in [rgba.red, rgba.green, rgba.blue])
        self.syncing = True
        entry.set_text(color)
        entry.remove_css_class("error")
        self.syncing = False
        colors = palette(self.current)
        colors[index] = color
        self.change({"colors": colors})

    def add_color(self, _button):
        colors = palette(self.current)
        if len(colors) < 16:
            self.change({"colors": colors + ["#FF8EDB"]})
            self.rebuild_palette()

    def remove_color(self, _button, index):
        colors = palette(self.current)
        if len(colors) > 1:
            colors.pop(index)
            self.change({"colors": colors})
            self.rebuild_palette()

    def file_changed(self, _monitor, file, other_file, _event):
        if not self.snapshot_data:
            return
        target = Path(self.snapshot_data["path"]).name
        if file.get_basename() != target and (not other_file or other_file.get_basename() != target):
            return
        if self.refresh_source:
            GLib.source_remove(self.refresh_source)
        self.refresh_source = GLib.timeout_add(350, self.refresh_from_disk)

    def refresh_from_disk(self):
        self.refresh_source = 0
        if not self.pending and not self.saving:
            self.read_snapshot()
        return GLib.SOURCE_REMOVE

    def read_snapshot(self):
        baseline = self.snapshot_data["revision"] if self.snapshot_data else None

        def done(data, error):
            latest = self.snapshot_data["revision"] if self.snapshot_data else None
            if latest == baseline:
                self.on_snapshot(data, error)

        self.submit(self.backend.snapshot, done)

    def manual_refresh(self, _button):
        if self.saving:
            return
        if self.pending:
            self.confirm("Перечитать настройки?", "Несохранённые правки в окне будут отменены. Файл на диске останется без изменений.", "Перечитать", self.discard_and_refresh)
        else:
            self.read_snapshot()

    def discard_and_refresh(self):
        self.pending.clear()
        self.snapshot_data = None
        self.current = None
        self.content.set_sensitive(False)
        self.master.set_sensitive(False)
        self.reset_button.set_sensitive(False)
        if self.save_source:
            GLib.source_remove(self.save_source)
            self.save_source = 0
        self.read_snapshot()

    def confirm(self, title, detail, action, callback):
        dialog = Gtk.AlertDialog(message=title, detail=detail, buttons=["Отмена", action], cancel_button=0, default_button=0)

        def chosen(alert, result):
            try:
                if alert.choose_finish(result) == 1:
                    callback()
            except GLib.Error:
                pass

        dialog.choose(self, None, chosen)

    def confirm_reset(self, _button):
        if self.saving:
            return
        self.confirm("Вернуть исходные настройки?", "Будет выбран Osu! Classic и восстановлены стандартные параметры. Мои пресеты сохранятся. Текущий config.toml сначала сохранится рядом как .backup. Автозапуск Hyprland не изменится.", "Сбросить", self.reset_settings)

    def reset_settings(self):
        self.pending.clear()
        if self.save_source:
            GLib.source_remove(self.save_source)
            self.save_source = 0
        self.saving = True
        self.content.set_sensitive(False)
        self.master.set_sensitive(False)
        self.reset_button.set_sensitive(False)

        def done(data, error):
            self.saving = False
            if error:
                self.close_after_save = False
                self.content.set_sensitive(True)
                self.master.set_sensitive(True)
                self.reset_button.set_sensitive(True)
                self.note(error, True)
                return
            self.snapshot_data = None
            self.on_snapshot(data, None)
            self.note(f"✓ Настройки сброшены · резервная копия: {Path(data['backup']).name}")
            if self.close_after_save:
                self.finish_close()

        revision = self.snapshot_data["revision"]
        self.submit(lambda: self.backend.update(revision, reset=True), done)

    def open_config(self, _button):
        if not self.snapshot_data:
            return
        try:
            Gio.AppInfo.launch_default_for_uri(Gio.File.new_for_path(self.snapshot_data["path"]).get_uri(), None)
        except GLib.Error as error:
            self.note(str(error), True)

    def poll_status(self):
        if self.closed:
            return GLib.SOURCE_REMOVE
        if not self.status_busy and not self.engine_busy:
            self.status_busy = True

            def done(data, error):
                self.status_busy = False
                if not error:
                    self.daemon = data
                self.update_engine_view()

            self.submit(self.backend.status, done)
        return GLib.SOURCE_CONTINUE

    def update_engine_view(self):
        running = self.daemon is not None
        enabled = self.current and self.current["enabled"]
        has_effects = self.current and bool(self.current["effects"])
        same_config = not (running and self.daemon.get("config_path") and self.snapshot_data and Path(self.daemon["config_path"]).resolve() != Path(self.snapshot_data["path"]).resolve())
        ready = running and self.daemon.get("bridge", False) and same_config
        live = ready and enabled and has_effects
        self.engine_label.set_text("Другой config.toml" if not same_config else "Работает" if running else "Остановлен")
        self.engine_detail.set_text("Другой каталог настроек" if not same_config else f"GPU · {self.daemon.get('outputs', 0)} монитор(а)" if ready else "Bridge не подключён" if running else "Движок не запущен")
        self.engine_button.set_label("Остановить" if running else "Запустить")
        self.engine_button.set_sensitive(not self.engine_busy and same_config)
        if running:
            self.engine_button.remove_css_class("primary")
        else:
            self.engine_button.add_css_class("primary")
        self.status_dot.remove_css_class("stopped") if live else self.status_dot.add_css_class("stopped")
        self.live_badge.set_text("Работает" if live else "Нет эффектов" if ready and enabled and not has_effects else "Пауза" if ready and not enabled else "Остановлен")
        self.live_badge.remove_css_class("offline") if live else self.live_badge.add_css_class("offline")
        self.preview_title.set_text("Двигайте курсор здесь" if live else "Выберите эффект ниже" if ready and enabled else "Эффекты выключены" if ready else "Другой файл настроек" if not same_config else "Запустите движок")
        self.preview_hint.set_text(("Клик — вспышка" if "click-burst" in self.current["effects"] else "") if live else "" if ready else "" if not same_config else "Кнопка «Запустить» слева")

    def control_engine(self, _button):
        if self.engine_busy:
            return
        command = "stop" if self.daemon else "start"
        self.engine_busy = True
        self.engine_button.set_sensitive(False)
        self.engine_button.set_label("Останавливаем…" if command == "stop" else "Запускаем…")

        def done(_data, error):
            self.engine_busy = False
            if error:
                self.note(error, True)
            self.poll_status()
            self.update_engine_view()

        self.submit(lambda: self.backend.command(command), done)

    def on_close(self, _window):
        if self.failed and self.pending:
            self.confirm("Закрыть без сохранения?", "Сохранение не удалось. Несохранённые изменения в окне будут потеряны; конфигурация на диске не изменится.", "Закрыть", self.finish_close)
            return True
        if self.pending or self.saving:
            self.close_after_save = True
            self.save_pending()
            return True
        self.finish_close()
        return True

    def finish_close(self):
        if self.closed:
            return
        self.closed = True
        for source in [self.status_source, self.save_source, self.refresh_source, self.window_style_source]:
            if source:
                GLib.source_remove(source)
        if self.monitor:
            self.monitor.cancel()
        self.executor.shutdown(wait=False, cancel_futures=True)
        self.destroy()


class SettingsApplication(Gtk.Application):
    def __init__(self, binary, application_id="io.github.starrycursor.Settings"):
        super().__init__(application_id=application_id, flags=Gio.ApplicationFlags.DEFAULT_FLAGS)
        self.backend = Backend(binary)
        self.window = None

    def do_startup(self):
        Gtk.Application.do_startup(self)
        Gtk.Window.set_default_icon_name("starry-cursor")
        settings = Gtk.Settings.get_default()
        if settings.find_property("gtk-interface-color-scheme"):
            settings.set_property("gtk-interface-color-scheme", Gtk.InterfaceColorScheme.DARK)
        else:
            settings.set_property("gtk-application-prefer-dark-theme", True)
        provider = Gtk.CssProvider()
        provider.load_from_path(str(HERE / "style.css"))
        # Keep the flat black UI intact even when gtk.css contains
        # a full user theme. Scoped selectors affect only this process/window;
        # no system or user GTK configuration is changed.
        Gtk.StyleContext.add_provider_for_display(Gdk.Display.get_default(), provider, Gtk.STYLE_PROVIDER_PRIORITY_USER + 1)
        self.set_resource_base_path("/io/github/starrycursor/Settings")

    def do_activate(self):
        if self.window is None or self.window.closed:
            self.window = SettingsWindow(self, self.backend)
        self.window.present()


def main():
    parser = argparse.ArgumentParser(description="Настройки Starry Cursor")
    parser.add_argument("--binary", type=Path, required=True)
    args = parser.parse_args()
    if not args.binary.is_file():
        parser.error("Не найден исполняемый файл starry-cursor")
    app = SettingsApplication(args.binary.resolve())
    return app.run([sys.argv[0]])


if __name__ == "__main__":
    raise SystemExit(main())
