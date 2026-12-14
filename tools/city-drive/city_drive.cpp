// Optional ViceHook script for the Ocean Beach benchmark. See docs/city-drive.md.
//
// The game streams collision and road nodes around the player, not around a focus point, so the player is moved
// to the start first (held frozen until the ground there has loaded) and only then is the road looked up. Moving
// only the streaming focus unloaded the player's surroundings and never resolved the distant road.
#include <windows.h>
#include <cmath>
#include <cstdarg>
#include <cstdio>
#include <initializer_list>
#include <mutex>
#include "natives.h"

using Moving = void (*)();
using Finished = int (*)(int);
static std::mutex request_lock;
static Moving moving;
static Finished finished;

extern "C" __declspec(dllexport) int CityDriveRequestV1(Moving begin, Finished end) {
    std::lock_guard guard(request_lock);
    if (moving || !begin || !end) return 0;
    moving = begin;
    finished = end;
    return 1;
}

// Shore Dr, Ocean Beach, south to north: addresses on the street from GTA VI Landmarks Data (gtadb.org, CC BY 4.0).
// They are building fronts, not the road: each is snapped to its nearest road node when the car is close enough
// for that road to be loaded, and the start is found on the street, never on a roof.
static constexpr Vector3 route[] = {
    {1970.2f, 8.1f, 0},     // The Sumerian Hotel (start)
    {1910.5f, 395.6f, 0},   // Atlantis Hotel
    {1947.9f, 680.4f, 0},   // Paramour Hotel
    {2001.1f, 908.2f, 0},   // Dominion Hotel (finish)
};
static constexpr int route_len = sizeof route / sizeof *route;
static constexpr uint64_t coquette = 0x96F79E5E3405B7E9ull;
static constexpr int drive_style = 786603;   // obeys traffic, keeps its lane
static constexpr float cruise = 32.f;        // m/s
static constexpr float snap_within = 180.f;  // road nodes are loaded around the car
static constexpr float pass_within = 25.f;   // an intermediate point is passed
static constexpr float arrive_within = 15.f;

static void log(const char* fmt, ...) {
    char line[256];
    va_list args;
    va_start(args, fmt);
    vsnprintf(line, sizeof line, fmt, args);
    va_end(args);
    logLine(line);
}

// The SDK declares model arguments as 32-bit hashes; this build's model natives take the full 64-bit key.
static void request_model(uint64_t key) { vh::invoke<void>(0x9DB903CF05D701C5ull, key, FALSE); }
static bool model_loaded(uint64_t key) { return (vh::invoke<uint64_t>(0x622A2E49ED7C4747ull, key) & 255) != 0; }
static void release_model(uint64_t key) { vh::invoke<void>(0xD742B065B5269106ull, key); }

static float flat(Vector3 a, Vector3 b) { return std::hypot(a.x - b.x, a.y - b.y); }
static bool yes(BOOL b) { return (b & 255) != 0; }

// The highest solid surface below `from`. From 1000 m that is a roof; from just above street level, the street.
static bool ground_at(float x, float y, float* z, float from = 30.f) {
    alignas(16) float found[4]{}, normal[4]{};
    if (!yes(MISC::GET_GROUND_Z_AND_NORMAL_FOR_3D_COORD(Vector3{x, y, from},
            reinterpret_cast<Any>(found), reinterpret_cast<Any>(normal))))
        return false;
    *z = found[0];
    return std::isfinite(*z);
}

// The game writes a full 16-byte vector and a full cell for the heading: buffers sized for that.
static bool node_at(Vector3 probe, Vector3* node, float* heading, float within) {
    alignas(16) float pos[8]{}, hdg[4]{};
    const bool ok = yes(PATHFIND::GET_CLOSEST_VEHICLE_NODE_WITH_HEADING(probe,
        reinterpret_cast<Any>(pos), reinterpret_cast<Any>(hdg), 1, 3.f, FALSE));
    const Vector3 n{pos[0], pos[1], pos[2]};
    if (!ok || !std::isfinite(n.x) || !std::isfinite(n.y) || !std::isfinite(n.z) || (n.x == 0 && n.y == 0) ||
        flat(probe, n) > within)
        return false;
    *node = n;
    if (heading) {
        float h = hdg[0];
        if (std::isfinite(h) && std::fabs(h) <= 6.3f) h *= 57.29578f;  // radians in this build: the setters take degrees
        *heading = std::isfinite(h) ? h : 0.f;
    }
    return true;
}

// The nearest road node to a point: probed at street heights and, failing that, on a ring around it.
static bool road_node(Vector3 near_to, Vector3* node, float* heading) {
    for (float z : {near_to.z, 2.f, 6.f, 12.f})
        if (node_at(Vector3{near_to.x, near_to.y, z}, node, heading, 150.f)) return true;
    for (float r : {25.f, 50.f})
        for (int i = 0; i < 8; ++i) {
            const float a = i * 0.785398f;
            if (node_at(Vector3{near_to.x + r * std::cos(a), near_to.y + r * std::sin(a), near_to.z}, node, heading, 150.f + r))
                return true;
        }
    return false;
}

static float heading_to(Vector3 from, Vector3 to) {
    return std::atan2(-(to.x - from.x), to.y - from.y) * 57.29578f;  // the game's heading: 0 north, counter-clockwise
}

static void place(const Ped& ped, Vector3 at) { ENTITY::SET_ENTITY_COORDS(ped, at, FALSE, FALSE, FALSE, FALSE, -1.f); }

// Move the frozen player over (x, y) at a few heights until the ground's collision has streamed in, then put them on it.
static bool teleport_player(const Ped& ped, float x, float y, float* ground) {
    static constexpr float heights[] = {40.f, 140.f, 8.f, 280.f, 450.f};
    ENTITY::FREEZE_ENTITY_POSITION(ped, TRUE);
    const auto until = GetTickCount64() + 15000;
    bool found = false;
    while (!found && GetTickCount64() < until) {
        for (float h : heights) {
            const auto step = GetTickCount64() + 800;
            while (GetTickCount64() < step) {
                place(ped, Vector3{x, y, h});
                STREAMING::REQUEST_COLLISION_AT_COORD(Vector3{x, y, h});
                if (ground_at(x, y, ground, 30.f) || ground_at(x, y, ground, 80.f)) { found = true; break; }
                WAIT(0);
            }
            if (found) break;
        }
    }
    if (!found) return false;
    // Held just above it until the game says the collision around the player has loaded.
    const auto settle = GetTickCount64() + 3000;
    do {
        place(ped, Vector3{x, y, *ground + 1.f});
        STREAMING::REQUEST_COLLISION_AT_COORD(Vector3{x, y, *ground});
        WAIT(0);
        float again;
        if (ground_at(x, y, &again, *ground + 5.f) && std::fabs(again - *ground) > 0.3f) *ground = again;
    } while (!yes(ENTITY::HAS_COLLISION_LOADED_AROUND_ENTITY(ped)) && GetTickCount64() < settle);
    return true;
}

static void release_player(const Ped& ped) {
    ENTITY::FREEZE_ENTITY_POSITION(ped, FALSE);
    ENTITY::SET_ENTITY_VELOCITY(ped, Vector3{});
}

static void give_goal(const Ped& ped, const Vehicle& car, Vector3 to) {
    PED::SET_DRIVER_ABILITY(ped, 1.f);
    TASK::TASK_VEHICLE_DRIVE_TO_COORD(ped, car, to, cruise, 1, 0, drive_style, arrive_within * 0.5f, -1.f);
    TASK::SET_DRIVE_TASK_DRIVING_STYLE(ped, Hash(drive_style));
    TASK::SET_DRIVE_TASK_CRUISE_SPEED(ped, cruise);
}

static bool drive(Moving begin) {
    const Ped ped = PLAYER::PLAYER_PED_ID();
    if (getGameVersion() != 1794606036 || !ped.valid() || !yes(PLAYER::IS_PLAYER_PLAYING(PLAYER::GET_PLAYER_INDEX()))) {
        showNotification("City benchmark: load a save and enter the world first.");
        return false;
    }
    if (yes(PED::IS_PED_IN_ANY_VEHICLE(ped, FALSE, FALSE, FALSE))) {
        TASK::CLEAR_PED_TASKS_IMMEDIATELY(ped, FALSE, FALSE);
        WAIT(0);
    }

    showNotification("City benchmark: moving to Ocean Beach...");
    logLine("CityDrive: teleporting the player to the start");
    float ground = 0;
    if (!teleport_player(ped, route[0].x, route[0].y, &ground)) {
        release_player(ped);
        logLine("CityDrive: the ground at the start never loaded");
        showNotification("City benchmark: the start area did not load.");
        return false;
    }
    log("CityDrive: at the start, ground %.1f", ground);

    // Road nodes stream in with the player there now.
    Vector3 start{};
    float heading = 0;
    auto until = GetTickCount64() + 10000;
    bool have_road = false;
    while (!(have_road = road_node(Vector3{route[0].x, route[0].y, ground}, &start, &heading)) && GetTickCount64() < until)
        WAIT(0);
    if (have_road) {
        // Stand on that road, so the car spawns where the world around it has loaded.
        float road_ground = start.z;
        if (ground_at(start.x, start.y, &road_ground, start.z + 3.f)) start.z = road_ground;
        place(ped, Vector3{start.x, start.y, start.z + 1.f});
        log("CityDrive: start road %.1f %.1f %.1f heading %.1f", start.x, start.y, start.z, heading);
    } else {
        // No road node answered: start on the street where the player stands, facing the next point.
        start = Vector3{route[0].x, route[0].y, ground};
        heading = heading_to(start, route[1]);
        log("CityDrive: no road node at the start; starting at %.1f %.1f %.1f facing %.1f", start.x, start.y, start.z, heading);
    }
    WAIT(0);

    request_model(coquette);
    until = GetTickCount64() + 15000;
    while (!model_loaded(coquette) && GetTickCount64() < until) {
        WAIT(50);
        request_model(coquette);
    }
    Vehicle car{};
    const bool spawned = model_loaded(coquette) &&
        spawnVehicle(coquette, Vector3{start.x, start.y, start.z + 0.5f}, heading, &car) && car.valid();
    release_model(coquette);
    if (!spawned) {
        release_player(ped);
        logLine("CityDrive: the vehicle did not spawn");
        showNotification("City benchmark: car unavailable.");
        return false;
    }
    VEHICLE::SET_VEHICLE_ON_GROUND_PROPERLY(car, FALSE, 0, FALSE);
    release_player(ped);
    PED::SET_PED_INTO_VEHICLE(ped, car, -1);
    until = GetTickCount64() + 15000;
    bool ready = false;
    do {
        WAIT(0);
        ready = yes(PED::IS_PED_IN_VEHICLE(ped, car, FALSE, FALSE, FALSE)) && yes(ENTITY::HAS_COLLISION_LOADED_AROUND_ENTITY(car));
    } while (!ready && GetTickCount64() < until);
    if (!ready) {
        logLine("CityDrive: the player was not seated");
        showNotification("City benchmark: could not seat the player.");
        ENTITY::SET_ENTITY_AS_NO_LONGER_NEEDED(reinterpret_cast<Any>(&car));
        return false;
    }
    VEHICLE::SET_VEHICLE_ENGINE_ON(car, TRUE, TRUE, FALSE);

    int leg = 1;
    bool snapped = false;
    Vector3 target{route[leg].x, route[leg].y, start.z};
    give_goal(ped, car, target);
    logLine("CityDrive: AI drive assigned; waiting for movement");
    showNotification("City benchmark: driving the Ocean Beach route.");

    bool started = false, arrived = false;
    auto still_since = GetTickCount64();
    int retries = 0;
    until = GetTickCount64() + 30000;
    while (GetTickCount64() < until) {
        WAIT(0);
        if (!yes(PED::IS_PED_IN_VEHICLE(ped, car, FALSE, FALSE, FALSE)) || yes(PED::IS_PED_DEAD_OR_DYING(ped, TRUE))) {
            logLine("CityDrive: the player left the car");
            break;
        }
        const Vector3 pos = ENTITY::GET_ENTITY_COORDS(car, TRUE);
        const float speed = ENTITY::GET_ENTITY_SPEED(car);
        if (!started && speed > 1.f && flat(pos, start) > 2.f) {
            begin();
            logLine("CityDrive: vehicle moving; capture started");
            started = true;
            until = GetTickCount64() + 300000;
        }
        static ULONGLONG next_snap = 0;
        if (!snapped && flat(pos, route[leg]) < snap_within && GetTickCount64() >= next_snap) {
            next_snap = GetTickCount64() + 500;
            Vector3 node{};
            if (road_node(Vector3{route[leg].x, route[leg].y, pos.z}, &node, nullptr)) {
                target = node;
                snapped = true;
                give_goal(ped, car, target);
                log("CityDrive: waypoint %d snapped to %.1f %.1f %.1f", leg, node.x, node.y, node.z);
            }
        }
        const bool last = leg == route_len - 1;
        // Unsnapped (no road node answered), the point itself counts, a little more loosely.
        const float reach = (last ? arrive_within : pass_within) * (snapped ? 1.f : 2.5f);
        if (flat(pos, target) < reach) {
            if (last) { arrived = started; break; }
            ++leg;
            snapped = false;
            target = Vector3{route[leg].x, route[leg].y, pos.z};
            give_goal(ped, car, target);
            log("CityDrive: passed waypoint %d", leg - 1);
        }
        // Standing still for long (not a red light): give the task again, a few times at most.
        if (speed > 0.5f) still_since = GetTickCount64();
        else if (GetTickCount64() - still_since > 30000) {
            if (++retries > 3) { logLine("CityDrive: the car stopped moving"); break; }
            log("CityDrive: standing still, task given again (%d)", retries);
            give_goal(ped, car, target);
            still_since = GetTickCount64();
        }
    }
    if (!started) logLine("CityDrive: the car never started moving");
    TASK::CLEAR_PED_TASKS(ped, FALSE, FALSE);
    ENTITY::SET_ENTITY_AS_NO_LONGER_NEEDED(reinterpret_cast<Any>(&car));
    return arrived;
}

static void script() {
    for (;;) {
        WAIT(0);
        Moving begin;
        Finished end;
        {
            std::lock_guard guard(request_lock);
            begin = moving;
            end = finished;
        }
        if (!begin) continue;
        logLine("CityDrive: request received");
        const bool arrived = drive(begin);
        const int saved = end(arrived);
        logLine(saved ? "CityDrive: results saved" : "CityDrive: run ended without a result");
        showNotification(saved ? "Ocean Beach complete: results in data/benchmarks." :
                                 "City benchmark ended without a valid result.");
        std::lock_guard guard(request_lock);
        moving = nullptr;
        finished = nullptr;
    }
}

BOOL APIENTRY DllMain(HMODULE module, DWORD reason, LPVOID) {
    if (reason == DLL_PROCESS_ATTACH) { DisableThreadLibraryCalls(module); scriptRegister(module, script); }
    if (reason == DLL_PROCESS_DETACH) scriptUnregister(module);
    return TRUE;
}
