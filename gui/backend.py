"""Small, GTK-independent adapter. Rust remains the source of configuration truth."""
import copy
import json
import re
import subprocess

PRESETS = [
    ("osu-classic", "Osu! Classic", "Голубые звёзды · быстрый след", "✧"),
    ("dreamy", "Dreamy", "Розовый свет · мягкое падение", "☾"),
    ("cyber-neon", "Cyber Neon", "Неоновые искры · комета", "ϟ"),
    ("minimal", "Minimal", "Лёгкий след · ничего лишнего", "·"),
    ("custom", "Custom", "Ваш собственный звёздный стиль", "✦"),
]
EFFECTS = [
    ("star-trail", "Star Trail", "Контурные звёзды вдоль траектории"),
    ("falling-stars", "Falling Stars", "Падение звёзд с гравитацией"),
    ("sparkle", "Sparkle", "Мерцающие четырёхлучевые искры"),
    ("click-burst", "Click Burst", "Вспышка и светящееся кольцо при клике"),
    ("comet-trail", "Comet Trail", "Плавный светящийся шлейф"),
    ("magic-dust", "Magic Dust", "Облако дрейфующей волшебной пыли"),
]
STYLE_KEYS = (
    "effects", "particle_count", "particle_size", "lifetime", "gravity",
    "glow_intensity", "trail_length", "colors", "rotation_speed", "mouse_speed_influence",
)
SYSTEM_KEYS = ("max_particles", "fps_limit")
PRESET_KEYS = STYLE_KEYS + SYSTEM_KEYS
USER_PRESET_PREFIX = "user:"


def window_style_script(clients, pid, application_id):
    """Only the caller's own settings window, never the active or a foreign window."""
    window = next((w for w in clients if w.get("pid") == pid and w.get("class") == application_id
                   and w.get("title") == "Starry Cursor — Настройки"), None)
    if window is None:
        return None
    address = window.get("address", "")
    if not re.fullmatch(r"0x[0-9a-fA-F]+", address):
        raise RuntimeError("Hyprland вернул неверный адрес окна настроек")
    properties = {
        "opacity": "1", "opacity_inactive": "1", "opacity_fullscreen": "1",
        "opacity_override": "1", "opacity_inactive_override": "1", "opacity_fullscreen_override": "1",
        "rounding": "0", "no_shadow": "1", "no_blur": "1", "no_dim": "1",
    }
    return "\n".join(
        f'hl.dispatch(hl.dsp.window.set_prop({{window="address:{address}",prop="{key}",value="{value}"}}))'
        for key, value in properties.items()
    )


def palette(resolved):
    colors = resolved["colors"]
    if colors and isinstance(colors[0], str):
        return list(colors)
    return ["#" + "".join(f"{round(c * 255):02X}" for c in color) for color in colors]


def custom_changes(resolved, changes):
    """Materialize the selected preset before switching to Custom: no visual jump."""
    result = {}
    saved = resolved["preset"].startswith(USER_PRESET_PREFIX)
    if resolved["preset"] != "custom" and any(k in (PRESET_KEYS if saved else STYLE_KEYS) for k in changes):
        result = {key: copy.deepcopy(resolved[key]) for key in PRESET_KEYS}
        result["colors"] = palette(resolved)
        result["preset"] = "custom"
    result.update(changes)
    return result


def preset_changes(resolved, name):
    if name == "custom":
        result = {key: copy.deepcopy(resolved[key]) for key in PRESET_KEYS}
        result["colors"] = palette(resolved)
    else:
        keys = PRESET_KEYS if name.startswith(USER_PRESET_PREFIX) else STYLE_KEYS
        result = {key: None for key in keys}
    return dict(result, preset=name)


class Backend:
    def __init__(self, binary):
        self.binary = str(binary)

    def command(self, *args, payload=None):
        result = subprocess.run(
            [self.binary, *args], input=json.dumps(payload) if payload is not None else None,
            text=True, capture_output=True, timeout=10,
        )
        if result.returncode:
            raise RuntimeError(result.stderr.strip().removeprefix("Starry Cursor: ") or result.stdout.strip())
        return result.stdout.strip()

    def snapshot(self):
        return json.loads(self.command("config-json"))

    def update(self, revision, changes=None, reset=False, preset_action=None):
        payload = {"revision": revision, "set": changes or {}, "reset": reset}
        if preset_action is not None:
            payload["preset_action"] = preset_action
        return json.loads(self.command("configure", payload=payload))

    def status(self):
        try:
            return json.loads(self.command("status"))
        except RuntimeError:
            return None

    def style_window(self, pid, application_id):
        clients = subprocess.run(["hyprctl", "-j", "clients"], check=True, capture_output=True, text=True, timeout=3)
        script = window_style_script(json.loads(clients.stdout), pid, application_id)
        if script is None:
            return False
        result = subprocess.run(["hyprctl", "eval", script], capture_output=True, text=True, timeout=3)
        if result.returncode or "error:" in result.stdout.lower():
            raise RuntimeError(result.stdout.strip() or result.stderr.strip() or "Не удалось оформить окно Hyprland")
        return True
