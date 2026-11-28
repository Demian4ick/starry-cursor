// No rendering, polling, threads, input grabs, or blocking IPC inside Hyprland.
#include <hyprland/src/plugins/PluginAPI.hpp>
#include <hyprland/src/pointer/PointerManager.hpp>
#include <hyprland/src/managers/SessionLockManager.hpp>
#include <sys/socket.h>
#include <sys/un.h>
#include <unistd.h>
#include <chrono>
#include <cstdint>
#include <cstring>
#include <stdexcept>

static int fd = -1;
static sockaddr_un destination{};
static CHyprSignalListener moveListener, buttonListener;

// Native endian, local same-machine protocol. Keep in sync with src/ipc.rs.
struct Packet {
    uint32_t magic = 0x53545259;
    uint32_t kind = 0; // 0 motion, Linux button code for a press
    double x = 0, y = 0;
    uint64_t nanos = 0;
};
static_assert(sizeof(Packet) == 32);

static void sendPosition(Vector2D pos, uint32_t kind) {
    if (fd < 0 || g_pSessionLockManager->isSessionLocked())
        return;
    Packet p;
    p.kind = kind;
    p.x = pos.x;
    p.y = pos.y;
    p.nanos = std::chrono::duration_cast<std::chrono::nanoseconds>(std::chrono::steady_clock::now().time_since_epoch()).count();
    // Dropping a packet is preferable to ever delaying the compositor.
    (void)sendto(fd, &p, sizeof(p), MSG_DONTWAIT | MSG_NOSIGNAL,
                 reinterpret_cast<sockaddr*>(&destination), sizeof(destination));
}

APICALL EXPORT std::string PLUGIN_API_VERSION() { return HYPRLAND_API_VERSION; }

APICALL EXPORT PLUGIN_DESCRIPTION_INFO PLUGIN_INIT(HANDLE handle) {
    if (std::string(__hyprland_api_get_hash()) != __hyprland_api_get_client_hash())
        throw std::runtime_error("Starry Cursor: Hyprland ABI mismatch; rebuild the plugin");
    const char* runtime = getenv("XDG_RUNTIME_DIR");
    const char* signature = getenv("HYPRLAND_INSTANCE_SIGNATURE");
    if (!runtime || !signature)
        throw std::runtime_error("Starry Cursor: missing Hyprland environment");
    uint64_t hash = 0xcbf29ce484222325ULL;
    for (const unsigned char* c = reinterpret_cast<const unsigned char*>(signature); *c; ++c)
        hash = (hash ^ *c) * 0x100000001b3ULL;
    const auto path = std::format("{}/starry-{:016x}/input.sock", runtime, hash);
    if (path.size() >= sizeof(destination.sun_path))
        throw std::runtime_error("Starry Cursor: runtime socket path is too long");
    destination.sun_family = AF_UNIX;
    memcpy(destination.sun_path, path.c_str(), path.size() + 1);
    fd = socket(AF_UNIX, SOCK_DGRAM | SOCK_NONBLOCK | SOCK_CLOEXEC, 0);
    if (fd < 0)
        throw std::runtime_error("Starry Cursor: cannot create event socket");
    moveListener = Event::bus()->m_events.input.mouse.move.listen([](Vector2D pos, Event::SCallbackInfo&) { sendPosition(pos, 0); });
    buttonListener = Event::bus()->m_events.input.mouse.button.listen([](IPointer::SButtonEvent e, Event::SCallbackInfo&) {
        if (e.state == WL_POINTER_BUTTON_STATE_PRESSED)
            sendPosition(Pointer::mgr()->position(), e.button);
    });
    return {"starry-cursor-bridge", "Nonblocking pointer event bridge for Starry Cursor", "Starry Cursor", "0.1.0"};
}

APICALL EXPORT void PLUGIN_EXIT() {
    moveListener.reset();
    buttonListener.reset();
    if (fd >= 0)
        close(fd);
    fd = -1;
}
