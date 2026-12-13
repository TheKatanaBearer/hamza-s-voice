// findfile: fast multi-threaded file-name search across drives.
// usage: findfile <max> <root;root;...> <word> [word...]   every word must appear in the name
// Output: newest first, one per line: yyyy-mm-dd <tab> bytes <tab> path   (folders show <DIR>)
#define UNICODE
#define _UNICODE
#define NOMINMAX
#include <windows.h>
#include <algorithm>
#include <atomic>
#include <condition_variable>
#include <cstdio>
#include <cwctype>
#include <deque>
#include <mutex>
#include <string>
#include <thread>
#include <vector>
using namespace std;

struct Hit { wstring path; unsigned long long size, time; bool dir; };
static deque<wstring> work; static vector<Hit> hits; static vector<wstring> words;
static mutex mWork, mHits; static condition_variable cv; static int busy = 0;

static wstring lower(wstring s) { for (auto& c : s) c = towlower(c); return s; }

static bool skipDir(const wstring& n) {
    static const wchar_t* names[] = { L"$recycle.bin", L"system volume information", L"windows", L"node_modules",
        L".git", L"winsxs", L"__pycache__", L".venv", L"$windows.~bt", L"windowsapps", L"programdata",
        L"appdata", L"program files", L"program files (x86)" }; // still searched when given as a root
    for (auto s : names) if (n == s) return true;
    return false;
}

static void scan(const wstring& dir, vector<wstring>& subs) {
    WIN32_FIND_DATAW d;
    HANDLE h = FindFirstFileExW((L"\\\\?\\" + dir + L"\\*").c_str(), FindExInfoBasic, &d, FindExSearchNameMatch, nullptr, FIND_FIRST_EX_LARGE_FETCH);
    if (h == INVALID_HANDLE_VALUE) return;
    do {
        wstring name = d.cFileName;
        if (name == L"." || name == L"..") continue;
        bool isDir = d.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY;
        wstring low = lower(name);
        if (all_of(words.begin(), words.end(), [&](const wstring& w) { return low.find(w) != wstring::npos; })) {
            lock_guard<mutex> g(mHits);
            hits.push_back({ dir + L"\\" + name, (unsigned long long)d.nFileSizeHigh << 32 | d.nFileSizeLow,
                (unsigned long long)d.ftLastWriteTime.dwHighDateTime << 32 | d.ftLastWriteTime.dwLowDateTime, isDir });
        }
        if (isDir && !(d.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT) && !skipDir(low)) subs.push_back(dir + L"\\" + name);
    } while (FindNextFileW(h, &d));
    FindClose(h);
}

static void worker() {
    unique_lock<mutex> lk(mWork);
    for (;;) {
        cv.wait(lk, [] { return !work.empty() || busy == 0; });
        if (work.empty()) return;
        wstring dir = move(work.front()); work.pop_front(); ++busy;
        lk.unlock();
        vector<wstring> subs; scan(dir, subs);
        lk.lock();
        for (auto& s : subs) work.push_back(move(s));
        --busy; cv.notify_all();
    }
}

int wmain(int argc, wchar_t** argv) {
    if (argc < 4) { fputs("usage: findfile <max> <root;root> <word> [word...]\n", stderr); return 2; }
    size_t maxN = wcstoul(argv[1], nullptr, 10);
    wstring roots = argv[2];
    for (size_t p = 0; p <= roots.size();) {
        size_t q = min(roots.find(L';', p), roots.size());
        wstring r = roots.substr(p, q - p);
        while (!r.empty() && r.back() == L'\\') r.pop_back();
        if (!r.empty()) work.push_back(r);
        p = q + 1;
    }
    for (int i = 3; i < argc; i++) words.push_back(lower(argv[i]));
    vector<thread> ts;
    for (unsigned i = 0; i < max(4u, thread::hardware_concurrency()); i++) ts.emplace_back(worker);
    for (auto& t : ts) t.join();
    sort(hits.begin(), hits.end(), [](const Hit& a, const Hit& b) { return a.time > b.time; });
    SetConsoleOutputCP(CP_UTF8);
    for (size_t i = 0; i < hits.size() && i < maxN; i++) {
        FILETIME ft{ (DWORD)hits[i].time, (DWORD)(hits[i].time >> 32) }; SYSTEMTIME st; FileTimeToSystemTime(&ft, &st);
        int n = WideCharToMultiByte(CP_UTF8, 0, hits[i].path.c_str(), -1, nullptr, 0, nullptr, nullptr);
        string u(n, 0); WideCharToMultiByte(CP_UTF8, 0, hits[i].path.c_str(), -1, &u[0], n, nullptr, nullptr);
        if (hits[i].dir) printf("%04d-%02d-%02d\t<DIR>\t%s\n", st.wYear, st.wMonth, st.wDay, u.c_str());
        else printf("%04d-%02d-%02d\t%llu\t%s\n", st.wYear, st.wMonth, st.wDay, hits[i].size, u.c_str());
    }
    printf("%zu match(es)%s\n", hits.size(), hits.size() > maxN ? ", newest shown" : "");
}
