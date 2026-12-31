// What Studio's web requests do while the line is away: the same as on Windows, where hold.rs says
// why. A request that failed only for the line, and that is safe to ask twice, stays with curl's
// others in Studio's eyes and goes out again once its server can be reached. Files that take long
// get connections of their own, as in share.rs.
// Nothing here is Studio's or the Mac's, see tests/hold.cpp.
#pragma once
#include <algorithm>
#include <cstdint>
#include <cstdlib>
#include <cstring>
#include <iterator>
#include <map>
#include <set>
#include <string>
#include <strings.h>
#include <utility>
#include <vector>

namespace hold {
using Time = uint64_t; // in milliseconds, never 0
constexpr Time PATIENCE = 30'000, FILES = 120'000, NAMELESS = 600'000, LOOKS = 5'000;
constexpr Time FIRST = 250, LAST = 2'000, NEWS = 5'000;
// How long a test may stand still for the answer about where the sources of linked scripts are.
constexpr Time STILL = 5'000;
// How long one waits after its server went. A file waits for the line instead.
constexpr Time FOR_LINE = 0, NEVER = UINT64_MAX;
constexpr int NO_ADDRESS = 6, TIMED_OUT = 28;

struct Message {
    int kind;
    void *handle;
    int result;
};
// The user whose looks it asks for.
inline uint64_t whoseLooks(const char *url) {
    auto asks = strcasestr(url, "/avatar/avatar-fetch") ? strcasestr(url, "userId=") : nullptr;
    return asks ? strtoull(asks + 7, nullptr, 10) : 0;
}
// What a request does at its server. It asks, or says what Studio does for Roblox's own counts. It puts
// something to what it says, and a second time only makes one more equal version. Or anything else.
enum class Does { Read, Set, Change };
// What curl says about a finished request.
struct Request {
    const char *url;
    Does does;
    bool sent;
    long status;  // of the answer, 0 without one
    long refusal; // the proxy's own answer in place of a way there
};

inline std::string hostOf(const char *url) {
    if (strncmp(url, "https://", 8)) return {};
    return {url + 8, strcspn(url + 8, "/?:@")};
}
inline bool ends(const std::string &host, const char *name) {
    auto n = strlen(name);
    return host.size() > n && !strcasecmp(host.c_str() + host.size() - n, name);
}
inline bool hasFiles(const std::string &host) {
    return ends(host, ".rbxcdn.com") || !strcasecmp(host.c_str(), "contentdelivery.roblox.com");
}
inline bool isOurs(const std::string &host) { return ends(host, ".roblox.com") || ends(host, ".rbxcdn.com"); }
inline bool isService(const std::string &host) { return ends(host, ".roblox.com") && !ends(host, "cdn.roblox.com"); }
// What only hands out files or says where they are, also where it is asked with a POST.
inline bool isFile(const char *url) {
    auto host = hostOf(url);
    return hasFiles(host) || !strcasecmp(host.c_str(), "assetdelivery.roblox.com") ||
           !strncmp(url, "https://thumbnails.roblox.com/v1/batch", 38);
}
inline bool isSignIn(const char *url) {
    if (strcasestr(url, "/.well-known/")) return false; // only says where to sign in, the same to everybody
    auto host = hostOf(url);
    return !strcasecmp(host.c_str(), "auth.roblox.com") || !strcasecmp(host.c_str(), "www.roblox.com") ||
           strcasestr(url, "/oauth/") || strcasestr(url, "auth-token-service");
}
constexpr char ASSETS[] = "https://apis.roblox.com/assets/user-auth/v1/assets";
inline bool uploadUrl(const char *url) {
    return !strncmp(url, ASSETS, sizeof ASSETS - 1);
}
// One of a place, a model or a plugin that is there already.
inline bool isUpload(const char *method, const char *url) {
    return !strcmp(method, "PATCH") && uploadUrl(url) && url[sizeof ASSETS - 1] == '/';
}
// By the lists of net.rs and hold.rs.
inline Does does(const char *method, const char *url) {
    auto is = [&](const char *name) { return !strcmp(method, name); };
    auto to = [&](const char *known) { return !strncmp(url, known, strlen(known)); };
    if (is("GET") || is("HEAD")) return Does::Read;
    // These only ask, mostly for many at once. No path goes on after one that ends in a name.
    constexpr const char *questions[] = {
        "https://apis.roblox.com/validate-machine",
        "https://apis.roblox.com/product-experimentation-platform/",
        "https://users.roblox.com/v1/users",
        "https://users.roblox.com/v1/usernames/users",
        "https://apis.roblox.com/user-profile-api/v1/user/profiles/get-profiles",
        "https://apis.roblox.com/toolbox-service/v1/items/details",
        "https://apis.roblox.com/toolbox-service/v2/assets:search",
        "https://apis.roblox.com/game-passes/v1/game-passes:batchGet",
        "https://apis.roblox.com/asset-permissions-api/v1/assets/check-",
        "https://apis.roblox.com/experience-guidelines-service/v1beta1/multi-age-recommendation",
        "https://apis.roblox.com/experience-guidelines-service/v1beta1/multi-creator-eligibility",
        "https://develop.roblox.com/v1/universes/multiget",
        "https://develop.roblox.com/v1/assets/latest-versions",
        // The rest is for Roblox's counts, and an id that is made once.
        "https://apis.roblox.com/experience-signals-ingest/",
        "https://apis.roblox.com/user-heartbeats-api/",
        "https://apis.roblox.com/realtime-replay-api/",
        "https://apis.roblox.com/private-users-service/",
    };
    if (is("POST")) for (auto known : questions) if (to(known) && url[strlen(known)] != '/') return Does::Read;
    // Which packages are in a place, and what Studio keeps for its user.
    if ((is("POST") || is("PUT") || is("PATCH")) && (to("https://apis.roblox.com/packages-api/v1/places/") ||
                                                     to("https://apis.roblox.com/studio-user-settings/v1/user/studiodata/"))) return Does::Set;
    return isUpload(method, url) || (is("PATCH") && to("https://develop.roblox.com/")) ? Does::Set : Does::Change;
}

struct Server {
    std::string name;
    Time next;
    Time gone = 0;  // since when it can't be reached
    Time alone = 0; // since when another server of Roblox's answers, so it isn't the line
    Time pause = FIRST;
    long refusal = 0;
    void *tries = nullptr; // the one request that tries whether it is back
    bool known = false;    // it has answered in this process
    bool unnamed = false;  // it had no address at last
    bool missed = false;   // since it went, Studio had to do without a file of its

    void back() {
        gone = alone = 0;
        pause = FIRST;
        missed = false;
    }
    bool down() const { return gone && !alone; }
    // When something with that patience has waited long enough for it.
    Time over(Time patience) const {
        if (patience != FOR_LINE) return gone + patience;
        return alone ? alone + (!known ? PATIENCE : unnamed ? NAMELESS : FILES) : NEVER;
    }
};

// Files that take long come over several connections: on one, each lost packet slows all of them
// down. share.rs has the measurements behind these numbers.
class Files {
    std::map<void *, Time> with; // all that curl has, and since when if it is a file, or 0
    std::set<void *> wanted;     // those of them that are files or say where one is
    bool spread = false;         // one took too long. It stays so.
    size_t streams = 100;

    size_t count() const {
        return std::count_if(with.begin(), with.end(), [](auto &one) { return one.second; });
    }

public:
    static constexpr size_t CONNECTIONS = 32;
    static constexpr Time LONG = 2'000;

    // How many may share a connection from now on, or 0 if that stays.
    size_t added(void *handle, const char *url, Time now) {
        with[handle] = hasFiles(hostOf(url)) ? now : 0;
        if (isFile(url)) wanted.insert(handle);
        else wanted.erase(handle);
        if (!spread) return 0;
        // It counts for every server. What else is asked meanwhile stays on as few.
        auto files = count(), each = (std::max(files, with.size() - files) + CONNECTIONS - 1) / CONNECTIONS;
        return std::exchange(streams, each) == each ? 0 : each;
    }
    void ended(void *handle) {
        with.erase(handle);
        wanted.erase(handle);
    }
    size_t asked() const { return wanted.size(); }
    template<class F> void each(F what) const { for (auto &one : with) what(one.first); }

    // All files that curl has, the oldest first, once they turn out to take long. Those still
    // without an answer come sooner over a new connection.
    std::vector<void *> late(Time now) {
        if (spread || count() < 2 ||
            std::none_of(with.begin(), with.end(), [&](auto &one) { return one.second && now - one.second >= LONG; })) return {};
        spread = true;
        std::vector<std::pair<Time, void *>> files;
        for (auto &one : with) if (one.second) files.push_back({one.second, one.first});
        std::sort(files.begin(), files.end());
        std::vector<void *> late;
        for (auto &file : files) late.push_back(file.second);
        return late;
    }
};

// Roblox can't answer just now and says so, with a status of 500 to 599. Studio asks for most things once
// more, after three seconds, and for some never. again.rs has the reasons and the numbers.
class Later {
    static constexpr Time FIRST = 500, PATIENCE = 8'000, TIRED = 60'000, TOLD = 600'000;
    struct Waiting {
        Time since;
        int tries;
        Time next; // when it goes out again, or 0 once it has
    };
    std::map<void *, Waiting> waiting;
    std::map<std::string, Time> tired; // what Roblox couldn't answer in the end, and when

    // The same question about something else: the address without what has a number in it.
    static std::string question(const char *url) {
        std::string all, word;
        for (; *url && *url != '?'; url += *url == '/') {
            word.assign(url, strcspn(url, "/?"));
            url += word.size();
            if (word.find_first_of("0123456789") == word.npos) all += word + '/';
        }
        return all;
    }

public:
    std::string said; // for whoever drives Studio

    void forget(void *handle) { waiting.erase(handle); }
    // Whether a request that got this answer goes out again instead of back to Studio.
    bool keeps(void *handle, const char *url, long status, Time now) {
        auto before = waiting.find(handle);
        Waiting w = before == waiting.end() ? Waiting{now, 0, 0} : before->second;
        forget(handle);
        for (auto t = tired.begin(); t != tired.end();) t = now - t->second < TOLD ? std::next(t) : tired.erase(t);
        if (status < 500) {
            if (!tired.empty()) tired.erase(question(url));
            return false;
        }
        auto same = question(url);
        auto known = tired.find(same);
        if (!w.tries++ && known != tired.end() && now - known->second < TIRED) return false;
        w.next = now + (FIRST << std::min(w.tries - 1, 4));
        if (w.next - w.since < PATIENCE) {
            waiting[handle] = w;
            return true;
        }
        if (known == tired.end())
            said = hostOf(url) + " answered " + std::to_string(status) + " to all of " + std::to_string(w.tries) + " tries in " +
                   std::to_string(std::max<Time>((now - w.since) / 1000, 1)) + " s. What was asked for is missing.";
        tired[same] = now;
        return false;
    }
    // One that is to go out again.
    void *due(Time now) {
        for (auto &one : waiting) {
            if (!one.second.next || now < one.second.next) continue;
            one.second.next = 0;
            return one.first;
        }
        return nullptr;
    }
    Time next() const {
        Time next = NEVER;
        for (auto &one : waiting) if (one.second.next) next = std::min(next, one.second.next);
        return next;
    }
    size_t out() const {
        return std::count_if(waiting.begin(), waiting.end(), [](auto &one) { return one.second.next; });
    }
};
// What came of such an answer stays here until it is clear whether it is asked for again. What Studio
// once got of it would stand before the next one.
struct Answer {
    bool keeps = false;
    std::vector<std::pair<bool, std::string>> kept; // whether it is of the body, and the part

    // A line of the header, or a part of the body. Whether it stays here.
    bool take(bool body, const char *data, size_t n) {
        if (!body && n > 5 && !strncmp(data, "HTTP/", 5)) {
            auto status = (const char *)memchr(data, ' ', n - 1);
            keeps = status && status[1] == '5';
            kept.clear();
        }
        if (keeps) kept.push_back({body, {data, n}});
        return keeps;
    }
};

class Line {
    struct Held {
        size_t server;
        Time patience;
        Message message;
        bool out; // it is with curl again
    };
    std::vector<Server> servers;
    std::vector<Held> held;
    std::map<void *, Time> still; // what a test stands still for, and since when curl has it, or 0
    bool mute = false; // nothing has come since one of them took too long
    Time told = 0; // since when the line is down, as was said
    bool again = false; // a server that was away has answered since then
    Time calm = 0; // when it was said to be back

    Server &server(const std::string &name, Time now) {
        for (auto &s : servers) if (!strcasecmp(s.name.c_str(), name.c_str())) return s;
        servers.push_back({name, now});
        return servers.back();
    }
    // How long a test stands still for one that curl has since then. Studio asks a second time.
    Time until(Time since) const { return mute ? since : since + STILL; }
    bool awaited(const Server &s) const {
        return std::any_of(held.begin(), held.end(), [&](const Held &h) { return &servers[h.server] == &s; });
    }

public:
    bool lost = false; // a file never came because of the line
    std::string aside; // for the trace
    Files files;
    Later later;

    // Whether a test that begins waits for this one on Studio's main thread. See linked.rs.
    void standsStill(void *handle, bool test) {
        if (test) still[handle] = 0;
        else still.erase(handle);
    }
    // curl has it.
    void added(void *handle, Time now) {
        auto one = still.find(handle);
        if (one != still.end() && !one->second) one->second = now;
    }
    // The one that has kept a test for too long, if any.
    void *tooLong(Time now) {
        for (auto one = still.begin(); one != still.end(); ++one) {
            if (!one->second || now < until(one->second)) continue;
            auto handle = one->first;
            still.erase(one);
            mute = true;
            return handle;
        }
        return nullptr;
    }
    // Whether the line is known to be away.
    bool down() const { return mute || std::any_of(servers.begin(), servers.end(), [](const Server &s) { return s.down(); }); }

    // Drops what was held of that request. False if nothing was.
    bool forget(void *handle, Time *patience = nullptr) {
        for (auto &s : servers) if (s.tries == handle) s.tries = nullptr;
        for (auto h = held.begin(); h != held.end(); ++h) {
            if (h->message.handle != handle) continue;
            if (patience) *patience = h->patience;
            held.erase(h);
            return true;
        }
        return false;
    }
    // Studio gives the request up.
    void cancel(void *handle) {
        still.erase(handle);
        later.forget(handle);
        auto h = std::find_if(held.begin(), held.end(), [&](const Held &h) { return h.message.handle == handle; });
        if (h == held.end()) return;
        auto &s = servers[h->server];
        forget(handle);
        if (s.alone && !awaited(s)) s.back();
    }

    // Whether the finished request waits here instead of going back to Studio.
    bool keeps(const Message &message, const Request &request, Time now) {
        Time patience = FOR_LINE;
        bool before = forget(message.handle, &patience), stands = still.erase(message.handle);
        auto host = hostOf(request.url);
        if (host.empty() || isSignIn(request.url)) return false;
        bool ours = isOurs(host), file = isFile(request.url);
        auto &s = server(host, now);
        if (!message.result || request.status) {
            mute = false;
            s.known = true;
            again |= s.gone;
            s.back();
            size_t others = 0;
            if (ours) for (auto &other : servers) {
                if (!other.down()) continue;
                // One that nobody waits for may be back as well. If it stayed gone, it would have been
                // so for long when the line goes the next time, and nothing would wait for it.
                if (awaited(other)) other.alone = now, ++others;
                else other.back();
            }
            if (others) aside = host + " answers while " + std::to_string(others) + " others are out of reach";
            return ours && (request.does != Does::Change || file) && later.keeps(message.handle, request.url, request.status, now);
        }
        // No address of a proxy or a server, no connection, an HTTP/2 or TLS fault, nothing came,
        // sending or receiving failed, and an HTTP/2 stream's fault. Not a refused certificate.
        constexpr int failed[] = {5, NO_ADDRESS, 7, 16, 35, 52, 55, 56, 92};
        // Studio's own limit counts only for what went out. The others were waiting for a connection.
        bool late = message.result == TIMED_OUT && (file || !request.sent);
        if (!late && std::find(std::begin(failed), std::end(failed), message.result) == std::end(failed)) return false;
        if (request.sent && request.does == Does::Change && !file) return false;
        // A server of somebody else's may be off on purpose. Its name was there before, or nothing
        // of Roblox's can be reached either.
        if (!ours && !(message.result == NO_ADDRESS && s.known) &&
            std::none_of(servers.begin(), servers.end(), [&](const Server &other) {
                return ends(other.name, ".roblox.com") && other.gone && now - other.gone < PATIENCE;
            })) return false;
        if (!before) patience = file ? FOR_LINE : PATIENCE;
        if (!before && whoseLooks(request.url)) {
            // The line may have been down for long before a player asks.
            auto went = now;
            for (auto &other : servers) if (other.down()) went = std::min(went, other.gone);
            patience = went + LOOKS > now ? went + LOOKS - now : 1;
        }
        // One more of theirs is away. What still answered may have been on its way before.
        if (!s.gone && ours) for (auto &other : servers) other.alone = 0;
        if (!s.gone) s.gone = now;
        s.unnamed = message.result == NO_ADDRESS;
        s.refusal = request.refusal;
        if (stands || now >= s.over(patience)) {
            if (file && !stands) lost = s.missed = true;
            return false;
        }
        if (now >= s.next) {
            s.next = now + s.pause;
            s.pause = std::min(s.pause * 2, LAST);
        }
        held.push_back({size_t(&s - servers.data()), patience, message, false});
        return true;
    }

    // One that has waited long enough, for Studio, or one that is to go out again.
    bool due(Time now, Message &message, bool &over) {
        over = false;
        if (auto handle = later.due(now)) {
            message = {1, handle, 56}; // if curl doesn't take it
            return true;
        }
        for (auto h = held.begin(); h != held.end(); ++h) {
            auto &s = servers[h->server];
            over = s.gone && now >= s.over(h->patience);
            if (h->out || (s.gone && !over && (s.tries || now < s.next))) continue;
            message = h->message;
            if (over) {
                if (h->patience == FOR_LINE) lost = s.missed = true;
                held.erase(h);
                return true;
            }
            h->out = true;
            if (s.gone) s.tries = message.handle;
            return true;
        }
        return false;
    }

    // How many wait here, which Studio counts among those that curl has.
    size_t waiting() const {
        return later.out() + std::count_if(held.begin(), held.end(), [](const Held &h) { return !h.out; });
    }

    // For how long nothing that waits is due, or `most` if that is sooner.
    Time rest(Time now, Time most) const {
        auto next = later.next();
        most = std::min(most, next > now ? next - now : 0);
        for (auto &h : held) {
            auto &s = servers[h.server];
            if (h.out) continue;
            auto when = s.gone ? std::min(s.over(h.patience), s.tries ? NEVER : s.next) : now;
            most = std::min(most, when > now ? when - now : 0);
        }
        for (auto &one : still) if (one.second) most = std::min(most, until(one.second) > now ? until(one.second) - now : 0);
        return most;
    }

    // Since when a file waits for the line, or 0.
    Time waits() const {
        Time since = 0;
        for (auto &h : held) {
            auto gone = servers[h.server].gone;
            if (h.patience == FOR_LINE && gone && (!since || gone < since)) since = gone;
        }
        return since;
    }
    // How many of `coming` files wait for a server that alone is away. Where the line was, the servers come
    // back one after the other, so each has a moment for that. Studio can count more files than it has asked
    // for, mostly after the line was away: with no other on its way, all wait.
    uint64_t apart(uint64_t coming, Time now) const {
        size_t apart = 0, out = 0, others = later.out();
        for (auto &h : held) {
            if (h.patience != FOR_LINE) continue;
            auto alone = servers[h.server].alone;
            if (!alone || now - alone < NEWS) ++others;
            else ++apart, out += h.out;
        }
        return apart && !others && files.asked() <= out ? coming : std::min<uint64_t>(apart, coming);
    }

    // What is new of the line, for whoever drives Studio. One server that is away while others
    // answer isn't the line. A file whose server has no address waits all the same.
    std::string news(Time now) {
        if (!later.said.empty()) return std::exchange(later.said, {});
        const Server *down = nullptr;
        bool waits = false;
        for (auto &h : held) {
            auto &s = servers[h.server];
            waits |= s.gone;
            if (s.gone && (s.down() || (s.unnamed && h.patience == FOR_LINE)) && (!down || s.gone < down->gone)) down = &s;
        }
        // Where some answer and others don't, it seems to go and come with each of them.
        if (down && !told && now - std::max(down->gone, calm) >= NEWS) {
            told = down->gone;
            again = false;
            return "No connection to " + down->name + " for " + std::to_string((now - told) / 1000) + " s" +
                   (down->refusal ? ", the proxy answers " + std::to_string(down->refusal) : "") +
                   ". What was asked for goes on once it is back.";
        }
        // One that answers all the time, as with a way of its own past a proxy, says nothing of the others.
        if (down || !told || (waits && !again) || this->down()) return {};
        calm = now;
        auto since = std::exchange(told, 0);
        auto after = " after " + std::to_string((now - since) / 1000) + " s.";
        for (auto &s : servers)
            if (s.missed && s.gone == since) return s.name + " is still out of reach" + after + " Studio goes on without its files.";
        return "The connection is back" + after;
    }
};
}
