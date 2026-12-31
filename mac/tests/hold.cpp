// Which of Studio's web requests wait for the line, and for how long, by the same tests as in
// hold.rs. The unit tests of mac_way.rs build and run this.
#include "../headless/hold.h"
#include <cstdio>
#include <cstdlib>

using namespace hold;
static const char *const USER = "https://users.roblox.com/v1/users/1", *const PICTURE = "https://c0.rbxcdn.com/1";
#define CHECK(what) do { if (!(what)) { printf("hold.cpp:%d: %s\n", __LINE__, #what); exit(1); } } while (0)

struct Trial {
    static constexpr Time START = 1'000'000;
    Line line;
    long refusal = 0;

    // A read that never left ends after `ms`.
    bool ends(Time ms, uintptr_t handle, int result, const char *url, Does does = Does::Read, bool sent = false, long status = 0) {
        return line.keeps({1, (void *)handle, result}, {url, does, sent, status, refusal}, START + ms);
    }
    // The handle, or its negative for one that is over. 0 for none.
    intptr_t due(Time ms) {
        Message message;
        bool over;
        if (!line.due(START + ms, message, over)) return 0;
        return over ? -(intptr_t)message.handle : (intptr_t)message.handle;
    }
    Time rest(Time ms) { return line.rest(START + ms, 9'000); }
    std::string news(Time ms) { return line.news(START + ms); }
};

static bool has(const std::string &text, const char *part) { return text.find(part) != text.npos; }

static void onlyWhatIsSafeToAskTwiceWaits() {
    Trial t;
    // Somebody else's server may be off. A name that was there and isn't any more means the line.
    auto other = "https://example.com/";
    CHECK(!t.ends(0, 1, 7, other));
    CHECK(!t.ends(0, 1, 6, other));
    CHECK(!t.ends(0, 1, 0, other));
    CHECK(!t.ends(0, 1, 7, other));
    CHECK(t.ends(0, 1, 6, other));
    // Neither the sign-in, a refused certificate, nor what may already have done something.
    CHECK(!t.ends(0, 2, 7, "https://apis.roblox.com/oauth/v1/token"));
    CHECK(!t.ends(0, 2, 7, "https://auth.roblox.com/v2/logout"));
    CHECK(t.ends(0, 5, 7, "https://apis.roblox.com/oauth/.well-known/openid-configuration"));
    CHECK(!t.ends(0, 2, 7, "http://127.0.0.1:9/"));
    CHECK(!t.ends(0, 2, 60, USER));
    CHECK(!t.ends(0, 2, 56, USER, Does::Change, true));
    CHECK(t.ends(0, 2, 56, USER, Does::Change, false));
    CHECK(t.ends(0, 2, 56, USER, Does::Set, true));
    CHECK(t.ends(0, 3, 28, PICTURE));
    // Studio's limit is over: for an answer, or while there was no connection yet.
    CHECK(!t.ends(0, 4, 28, USER, Does::Read, true));
    CHECK(t.ends(0, 4, 28, USER));
    CHECK(!t.ends(0, 4, 60, USER));
}

static void whatARequestDoes() {
    CHECK(does("GET", USER) == Does::Read);
    CHECK(does("POST", "https://users.roblox.com/v1/users") == Does::Read);
    CHECK(does("POST", "https://users.roblox.com/v1/users/1/status") == Does::Change);
    CHECK(does("POST", "https://apis.roblox.com/product-experimentation-platform/v1/values") == Does::Read);
    CHECK(does("POST", "https://apis.roblox.com/oauth/v1/token") == Does::Change);
    CHECK(does("PATCH", "https://apis.roblox.com/assets/user-auth/v1/assets/7") == Does::Set);
    CHECK(does("POST", "https://apis.roblox.com/assets/user-auth/v1/assets") == Does::Change);
    CHECK(does("POST", "https://apis.roblox.com/packages-api/v1/places/7/packages") == Does::Set);
    CHECK(isService("apis.roblox.com") && !isService("c0.rbxcdn.com") && !isService("setup.cdn.roblox.com"));
}

static void oneRequestAtATimeTriesEachServer() {
    Trial t;
    for (int handle = 1; handle <= 3; ++handle) CHECK(t.ends(0, handle, 7, USER));
    CHECK(t.ends(0, 4, 7, PICTURE));
    CHECK(!t.due(100));
    CHECK(t.rest(100) == 150);
    CHECK(t.line.waiting() == 4);
    // Studio gives one up.
    CHECK(t.line.forget((void *)2));
    CHECK(t.due(250) == 1);
    CHECK(t.line.waiting() == 2);
    CHECK(t.rest(250) == 0);
    CHECK(t.due(250) == 4);
    CHECK(!t.due(700));
    CHECK(t.rest(700) == 9'000);
    CHECK(t.rest(29'999) == 1);
    CHECK(t.ends(700, 1, 7, USER));
    CHECK(!t.due(1'199));
    CHECK(t.due(1'200) == 3);
    // The rest goes at once when it is back.
    CHECK(!t.ends(1'300, 3, 0, USER));
    CHECK(t.due(1'300) == 1);
    CHECK(!t.due(1'300));
}

static void studioHearsOfItInTheEnd() {
    auto looks = "https://avatar.roblox.com/avatar/avatar-fetch/?userId=1";
    Trial t;
    CHECK(t.ends(0, 1, 6, looks) && t.ends(0, 2, 6, USER));
    const std::pair<Time, int> ends[] = {{5'000, 1}, {30'000, 2}};
    for (auto [ms, handle] : ends) {
        for (intptr_t n; (n = t.due(ms - 1));) {
            CHECK(n > 0);
            CHECK(t.ends(ms - 1, n, 6, n == 1 ? looks : USER));
        }
        CHECK(t.due(ms) == -handle);
    }
    CHECK(!t.line.forget((void *)1) && !t.line.forget((void *)2) && !t.line.lost);
    CHECK(!t.ends(31'000, 1, 6, USER));
    // One that comes while the line is down waits only for the rest of that time.
    Trial late;
    CHECK(late.ends(0, 1, 6, USER) && late.ends(3'000, 2, 6, looks));
    for (intptr_t n; (n = late.due(4'999));) {
        CHECK(n > 0);
        CHECK(late.ends(4'999, n, 6, n == 1 ? USER : looks));
    }
    CHECK(late.due(5'000) == -2);
    CHECK(whoseLooks(looks) == 1 && !whoseLooks(USER));
}

static void aFileWaitsForTheLineAndNotForOneServer() {
    const Time hour = 3'600'000;
    const struct { bool known; int fault; Time patience; } each[] = {{false, 7, 30'000}, {false, 6, 30'000}, {true, 7, 120'000}, {true, 6, 600'000}};
    for (auto [known, fault, patience] : each) {
        Trial t;
        CHECK(!known || !t.ends(0, 9, 0, PICTURE));
        CHECK(t.ends(0, 1, fault, PICTURE) && t.ends(0, 2, fault, PICTURE));
        CHECK(t.due(hour - 1) == 1);
        CHECK(t.ends(hour - 1, 1, fault, PICTURE));
        CHECK(t.line.waits() == Trial::START);
        CHECK(!t.ends(hour, 3, 0, USER));
        CHECK(t.due(hour + patience - 1) == 2);
        CHECK(t.ends(hour + patience - 1, 2, fault, PICTURE) && !t.line.lost);
        CHECK(t.due(hour + patience) == -1);
        CHECK(t.line.lost);
    }
}

static void aPictureLeavesOutTheFilesOfOneServerThatIsAway() {
    Trial t;
    auto apart = [&](Time ms, uint64_t coming = 2) { return t.line.apart(coming, Trial::START + ms); };
    CHECK(t.ends(0, 1, 6, PICTURE) && t.ends(0, 2, 6, PICTURE) && t.ends(0, 3, 6, USER));
    // Nothing of theirs answers: it is the line.
    CHECK(!apart(9'000));
    CHECK(!t.ends(9'000, 3, 0, USER));
    CHECK(!apart(13'999) && apart(14'000) == 2);
    CHECK(t.due(9'000) == 1);
    t.line.files.added((void *)1, PICTURE, Trial::START + 9'000);
    // Studio can count more than it has asked for. They count as these, unless another is on its way.
    CHECK(apart(14'000) == 2 && apart(14'000, 1) == 1 && apart(14'000, 5) == 5 && !apart(14'000, 0));
    t.line.files.added((void *)8, "https://thumbnails.roblox.com/v1/batch", Trial::START + 13'000);
    CHECK(apart(14'000, 5) == 2);
    t.line.files.ended((void *)8);
    t.line.files.ended((void *)1);
    CHECK(!t.news(9'000).empty() && t.ends(38'999, 1, 6, PICTURE));
    for (intptr_t n; (n = t.due(39'000));) CHECK(n < 0);
    CHECK(!apart(39'000));
    CHECK(!t.news(39'000).rfind("c0.rbxcdn.com is still out of reach after 39 s.", 0));
    CHECK(t.news(60'000).empty());
    // The next goes back to Studio at once, until it answers.
    CHECK(!t.ends(60'000, 4, 6, PICTURE) && t.line.lost);
    CHECK(!t.ends(61'000, 4, 0, PICTURE) && t.ends(62'000, 4, 6, PICTURE));
    // The only one is out as its time ends.
    Trial one;
    CHECK(one.ends(0, 1, 6, PICTURE) && !one.ends(1'000, 2, 0, USER) && one.due(5'000) == 1);
    CHECK(!one.news(5'000).empty() && !one.ends(31'000, 1, 6, PICTURE));
    CHECK(has(one.news(31'000), "is still out of reach after 31 s."));
}

static void aTestDoesNotWaitForItsLinkedScripts() {
    Trial t;
    auto lies = "https://assetdelivery.roblox.com/v3/assets/batch";
    auto stands = [&](Time ms, uintptr_t handle) {
        t.line.standsStill((void *)handle, true);
        t.line.added((void *)handle, Trial::START + ms);
    };
    // Its question fails at once without a line, and is no file that was lost. Others wait on.
    stands(0, 1);
    CHECK(!t.line.down());
    CHECK(!t.ends(100, 1, 7, lies) && !t.line.lost && t.line.down());
    CHECK(t.ends(100, 2, 7, lies));
    CHECK(!t.ends(200, 2, 0, lies) && !t.line.down());
    // Without an answer it has five seconds, from when curl got it first.
    t.line.standsStill((void *)3, true);
    CHECK(t.rest(300) == 9'000 && !t.line.tooLong(Trial::START + 60'000));
    stands(1'000, 3);
    t.line.added((void *)3, Trial::START + 2'000);
    CHECK(t.rest(2'000) == 4'000 && !t.line.tooLong(Trial::START + 5'999));
    CHECK(t.line.tooLong(Trial::START + 6'000) == (void *)3 && !t.line.tooLong(Trial::START + 6'000));
    // The next doesn't wait until something has come.
    CHECK(t.line.down());
    stands(6'100, 6);
    CHECK(!t.rest(6'100) && t.line.tooLong(Trial::START + 6'100) == (void *)6);
    CHECK(!t.ends(6'200, 2, 0, lies) && !t.line.down());
    stands(7'000, 4);
    t.line.cancel((void *)4);
    // The next that Studio asks with the same handle is none of them.
    t.line.standsStill((void *)5, true);
    t.line.standsStill((void *)5, false);
    t.line.added((void *)5, Trial::START + 8'000);
    CHECK(!t.line.tooLong(Trial::START + 60'000));
}

static void robloxIsAskedAgainForEightSeconds() {
    Trial t;
    std::string url;
    auto answers = [&](Time ms, uintptr_t handle, long status, int about = 1, Does does = Does::Read) {
        url = "https://groups.roblox.com/v2/groups/" + std::to_string(about) + "/users?limit=9";
        return t.ends(ms, handle, 0, url.c_str(), does, true, status);
    };
    Time now = 0;
    for (Time pause : {500, 1'000, 2'000, 4'000}) {
        CHECK(answers(now, 1, 503) && t.line.waiting() == 1 && t.rest(now) == pause);
        now += pause;
        CHECK(!t.due(now - 1) && t.due(now) == 1 && !t.due(now) && !t.line.waiting() && t.rest(now) == 9'000);
    }
    CHECK(!answers(now, 1, 503));
    CHECK(t.news(now) == "groups.roblox.com answered 503 to all of 5 tries in 7 s. What was asked for is missing.");
    // Studio hears of the next like it at once, and nobody a second time.
    CHECK(!answers(now + 59'999, 2, 500, 2) && answers(now + 60'000, 2, 500, 2));
    CHECK(!answers(now + 68'000, 2, 500, 2) && t.news(now + 68'000).empty());
    CHECK(t.ends(now, 3, 0, "https://groups.roblox.com/v1/roles", Does::Read, true, 502));
    t.line.cancel((void *)3);
    CHECK(!t.line.waiting());
    // One answer, and it is asked again as before.
    CHECK(!answers(now + 68'001, 4, 404, 4) && answers(now + 68'002, 5, 503, 5));
    // Not what does something, a sign-in or a game's own server.
    CHECK(!answers(now + 68'003, 6, 503, 6, Does::Change) && answers(now + 68'003, 6, 503, 6, Does::Set));
    CHECK(!t.ends(now, 7, 0, "https://apis.roblox.com/oauth/v1/token", Does::Read, true, 503));
    CHECK(!t.ends(now, 7, 0, "https://example.com/", Does::Read, true, 503));
}

static void studioGetsOnlyTheLastAnswer() {
    Answer answer;
    auto comes = [&](bool body, const std::string &text) { return answer.take(body, text.data(), text.size()); };
    CHECK(comes(false, "HTTP/2 503 \r\n") && comes(false, "\r\n") && comes(true, "later") && answer.kept.size() == 3);
    CHECK(answer.kept[2].first && answer.kept[2].second == "later");
    CHECK(!comes(false, "HTTP/1.1 200 OK\r\n") && !comes(true, "here") && answer.kept.empty());
    // A proxy lets it through first.
    CHECK(!comes(false, "HTTP/1.1 200 \r\n") && comes(false, "HTTP/2 500 \r\n") && answer.kept.size() == 1);
}

static void anAnswerThatWasOnItsWayDoesNotCount() {
    Trial t;
    CHECK(t.ends(0, 1, 7, PICTURE) && !t.ends(1, 9, 0, USER));
    CHECK(t.ends(2, 2, 7, USER));
    CHECK(t.due(3'600'000) == 1);
    CHECK(!t.line.lost);
}

static void anOldLossSaysNothingOfTheNext() {
    Trial t;
    // Studio hears of it while nothing can be reached, and nobody asks that server again.
    CHECK(t.ends(0, 1, 7, USER) && t.ends(0, 2, 7, PICTURE));
    CHECK(t.due(30'000) == -1);
    CHECK(!t.ends(31'000, 2, 0, PICTURE));
    CHECK(t.ends(90'000, 3, 7, USER));
    CHECK(t.news(94'999).empty() && has(t.news(95'000), "users.roblox.com for 5 s. "));
    // Studio gives it up as the others are back, before it is asked for again.
    CHECK(!t.ends(96'000, 4, 0, PICTURE));
    t.line.cancel((void *)3);
    CHECK(t.ends(200'000, 5, 7, USER));
    // This time only that one stays away, and the next doesn't wait for it.
    CHECK(!t.ends(200'100, 4, 0, PICTURE));
    CHECK(t.due(230'000) == -5);
    CHECK(!t.ends(231'000, 6, 7, USER));
}

static void whoeverDrivesStudioHearsOfTheLineOnce() {
    Trial t;
    CHECK(t.ends(0, 1, 6, PICTURE) && t.ends(1'000, 2, 6, USER));
    CHECK(t.news(4'999).empty());
    CHECK(has(t.news(5'000), "c0.rbxcdn.com for 5 s. "));
    CHECK(t.news(5'001).empty());
    // The file has no address yet, though somebody answers on a connection that was open.
    CHECK(!t.ends(59'000, 2, 0, USER));
    CHECK(t.news(60'000).empty());
    CHECK(!t.ends(61'000, 1, 0, PICTURE));
    CHECK(has(t.news(61'000), "after 61 s."));
    CHECK(!t.ends(62'000, 2, 0, USER));
    CHECK(t.news(62'000).empty());
    // Only one of theirs is shut out.
    CHECK(t.ends(63'000, 3, 7, "https://ecsv2.roblox.com/"));
    CHECK(!t.ends(63'000, 2, 0, USER));
    CHECK(t.news(69'000).empty());
    t.line.forget((void *)3);
    t.refusal = 407;
    CHECK(t.ends(70'000, 1, 56, USER) && t.ends(70'000, 2, 56, PICTURE));
    CHECK(has(t.news(75'000), " 5 s, the proxy answers 407. "));
    // One that was never away answers.
    CHECK(!t.ends(76'000, 3, 0, "https://apis.roblox.com/"));
    CHECK(t.news(76'000).empty());
    // One of the others does, and right after it the next one fails.
    CHECK(!t.ends(77'000, 1, 0, USER) && has(t.news(77'000), "after 7 s."));
    CHECK(t.ends(77'100, 1, 7, "https://games.roblox.com/"));
    CHECK(t.news(81'999).empty() && !t.news(82'000).empty());
    // Nobody waits for them any more. One that wasn't asked again yet says nothing of the line.
    t.line.forget((void *)1);
    t.line.forget((void *)2);
    CHECK(!t.ends(83'000, 3, 0, "https://apis.roblox.com/"));
    CHECK(has(t.news(83'000), "The connection is back after "));
}

// As in share.rs.
static void filesThatTakeLongGetConnectionsOfTheirOwn() {
    Files files;
    auto added = [&](Time ms, uintptr_t handle, const char *url = PICTURE) {
        return files.added((void *)handle, url, Trial::START + ms);
    };
    auto late = [&](Time ms) { return files.late(Trial::START + ms); };
    // A single file has the connection for itself, and what isn't a file doesn't count.
    CHECK(!added(0, 1) && !added(0, 301, USER) && !added(0, 302, USER));
    CHECK(late(60'000).empty());
    files.ended((void *)1);
    CHECK(!added(60'000, 5));
    std::vector<void *> all{(void *)5};
    for (uintptr_t handle = 6; handle <= 20; ++handle) {
        CHECK(!added(60'100, handle));
        all.push_back((void *)handle);
    }
    CHECK(!added(60'200, 4));
    all.push_back((void *)4);
    CHECK(late(61'999).empty());
    CHECK(late(62'000) == all);
    CHECK(late(90'000).empty());
    // One that goes out again counts once. Each has a connection of its own up to the 32nd.
    CHECK(added(62'000, 5) == 1 && !added(62'000, 6));
    for (uintptr_t handle = 21; handle <= 35; ++handle) CHECK(!added(62'000, handle));
    CHECK(added(62'000, 36) == 2 && !added(62'000, 37));
    // Many other questions at that moment stay on as few.
    size_t streams = 0;
    for (uintptr_t handle = 303; handle <= 400; ++handle) if (auto now = added(62'000, handle, USER)) streams = now;
    CHECK(streams == 4);
}

int main() {
    onlyWhatIsSafeToAskTwiceWaits();
    whatARequestDoes();
    oneRequestAtATimeTriesEachServer();
    studioHearsOfItInTheEnd();
    aFileWaitsForTheLineAndNotForOneServer();
    aPictureLeavesOutTheFilesOfOneServerThatIsAway();
    aTestDoesNotWaitForItsLinkedScripts();
    robloxIsAskedAgainForEightSeconds();
    studioGetsOnlyTheLastAnswer();
    anAnswerThatWasOnItsWayDoesNotCount();
    anOldLossSaysNothingOfTheNext();
    whoeverDrivesStudioHearsOfTheLineOnce();
    filesThatTakeLongGetConnectionsOfTheirOwn();
}
