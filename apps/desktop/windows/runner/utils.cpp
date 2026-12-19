#include "utils.h"

#include <flutter_windows.h>
#include <io.h>
#include <stdio.h>
#include <windows.h>

#include <cstdio>
#include <iostream>
#include <string>

namespace {

CRITICAL_SECTION g_log_cs;
bool g_log_cs_ready = false;
std::wstring g_log_path;

void CreateDirectoriesRecursiveW(const std::wstring& dir) {
  if (dir.empty()) return;
  std::wstring clean = dir;
  while (clean.size() > 3 && (clean.back() == L'\\' || clean.back() == L'/')) {
    clean.pop_back();
  }
  if (clean.empty()) return;
  if (::GetFileAttributesW(clean.c_str()) != INVALID_FILE_ATTRIBUTES) return;
  size_t slash = clean.find_last_of(L"\\/");
  if (slash != std::wstring::npos && slash > 2) {
    CreateDirectoriesRecursiveW(clean.substr(0, slash));
  }
  ::CreateDirectoryW(clean.c_str(), nullptr);
}

void EnsureLogPath() {
  if (!g_log_path.empty()) return;
  std::wstring log_dir = GetZiAgentLogsDirW();
  if (log_dir.empty()) {
    DWORD tn = ::GetTempPathW(0, nullptr);
    if (tn == 0) return;
    std::wstring tmp(tn, L'\0');
    DWORD got = ::GetTempPathW(tn, tmp.data());
    if (got == 0) return;
    tmp.resize(got);
    if (!tmp.empty() && tmp.back() != L'\\' && tmp.back() != L'/') tmp.push_back(L'\\');
    log_dir = tmp + L"ziagent-logs";
  }
  CreateDirectoriesRecursiveW(log_dir);
  if (!log_dir.empty() && log_dir.back() != L'\\' && log_dir.back() != L'/') {
    log_dir.push_back(L'\\');
  }
  g_log_path = log_dir + L"desktop-native.log";
}

void RotateIfTooLarge() {
  if (g_log_path.empty()) return;
  WIN32_FILE_ATTRIBUTE_DATA info{};
  if (::GetFileAttributesExW(g_log_path.c_str(), GetFileExInfoStandard, &info)) {
    uint64_t size = (static_cast<uint64_t>(info.nFileSizeHigh) << 32) | info.nFileSizeLow;
    if (size > 1024ull * 1024ull) {
      std::wstring backup = g_log_path + L".1";
      ::MoveFileExW(g_log_path.c_str(), backup.c_str(), MOVEFILE_REPLACE_EXISTING);
    }
  }
}

void WriteLineRaw(const char* level, const std::string& message) {
  if (g_log_path.empty()) return;
  SYSTEMTIME st{};
  ::GetLocalTime(&st);
  DWORD tid = ::GetCurrentThreadId();
  char prefix[96];
  std::snprintf(prefix, sizeof(prefix),
                "%04u-%02u-%02u %02u:%02u:%02u.%03u [tid=%lu] [%s] ",
                st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond,
                st.wMilliseconds, static_cast<unsigned long>(tid),
                level ? level : "INFO");
  std::string line(prefix);
  line.append(message);
  line.push_back('\n');

  HANDLE h = ::CreateFileW(g_log_path.c_str(), FILE_APPEND_DATA,
                           FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                           nullptr, OPEN_ALWAYS, FILE_ATTRIBUTE_NORMAL, nullptr);
  if (h != INVALID_HANDLE_VALUE) {
    DWORD written = 0;
    ::WriteFile(h, line.data(), static_cast<DWORD>(line.size()), &written, nullptr);
    ::CloseHandle(h);
  }
}

LONG WINAPI NativeUnhandledExceptionFilter(EXCEPTION_POINTERS* ep) {
  if (ep && ep->ExceptionRecord) {
    const auto* er = ep->ExceptionRecord;
    HMODULE mod = nullptr;
    wchar_t mod_path[MAX_PATH] = {};
    uint64_t rva = 0;
    if (::GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS |
                GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            static_cast<LPCWSTR>(er->ExceptionAddress), &mod) &&
        mod != nullptr) {
      ::GetModuleFileNameW(mod, mod_path, MAX_PATH);
      rva = reinterpret_cast<uintptr_t>(er->ExceptionAddress) -
            reinterpret_cast<uintptr_t>(mod);
    }
    std::string mod_utf8 = mod_path[0] ? Utf8FromUtf16(mod_path) : "<unknown>";
    char buf[512];
#if defined(_M_X64) || defined(__x86_64__)
    const auto* ctx = ep->ContextRecord;
    std::snprintf(
        buf, sizeof(buf),
        "UNHANDLED EXCEPTION code=0x%08lX addr=0x%p module=%s rva=0x%llX "
        "RIP=0x%llX RSP=0x%llX RAX=0x%llX RCX=0x%llX RDX=0x%llX",
        er->ExceptionCode, er->ExceptionAddress, mod_utf8.c_str(),
        static_cast<unsigned long long>(rva),
        ctx ? static_cast<unsigned long long>(ctx->Rip) : 0ULL,
        ctx ? static_cast<unsigned long long>(ctx->Rsp) : 0ULL,
        ctx ? static_cast<unsigned long long>(ctx->Rax) : 0ULL,
        ctx ? static_cast<unsigned long long>(ctx->Rcx) : 0ULL,
        ctx ? static_cast<unsigned long long>(ctx->Rdx) : 0ULL);
#else
    std::snprintf(buf, sizeof(buf),
                  "UNHANDLED EXCEPTION code=0x%08lX addr=0x%p module=%s rva=0x%llX",
                  er->ExceptionCode, er->ExceptionAddress, mod_utf8.c_str(),
                  static_cast<unsigned long long>(rva));
#endif
    NativeLog("FATAL", buf);
    // Fail fast: EXCEPTION_CONTINUE_SEARCH can leave a hung zombie process
    // (WER dialog) holding the single-instance mutex, so the app cannot be
    // restarted. Terminating here releases locks/sockets immediately.
    ::TerminateProcess(::GetCurrentProcess(), static_cast<UINT>(er->ExceptionCode));
  }
  return EXCEPTION_CONTINUE_SEARCH;
}

}  // namespace

void CreateAndAttachConsole() {
  if (::AllocConsole()) {
    FILE* unused;
    if (freopen_s(&unused, "CONOUT$", "w", stdout)) {
      _dup2(_fileno(stdout), 1);
    }
    if (freopen_s(&unused, "CONOUT$", "w", stderr)) {
      _dup2(_fileno(stdout), 2);
    }
    std::ios::sync_with_stdio();
    FlutterDesktopResyncOutputStreams();
  }
}

std::vector<std::string> GetCommandLineArguments() {
  int argc;
  wchar_t** argv = ::CommandLineToArgvW(::GetCommandLineW(), &argc);
  if (argv == nullptr) {
    return std::vector<std::string>();
  }

  std::vector<std::string> command_line_arguments;
  for (int i = 1; i < argc; i++) {
    command_line_arguments.push_back(Utf8FromUtf16(argv[i]));
  }
  ::LocalFree(argv);
  return command_line_arguments;
}

std::string Utf8FromUtf16(const wchar_t* utf16_string) {
  if (utf16_string == nullptr) {
    return std::string();
  }
  int input_length = static_cast<int>(wcsnlen(utf16_string, UNICODE_STRING_MAX_CHARS));
  int target_length = ::WideCharToMultiByte(
      CP_UTF8, WC_ERR_INVALID_CHARS, utf16_string,
      input_length, nullptr, 0, nullptr, nullptr);
  std::string utf8_string;
  if (target_length == 0 || static_cast<size_t>(target_length) > utf8_string.max_size()) {
    return utf8_string;
  }
  utf8_string.resize(target_length);
  int converted_length = ::WideCharToMultiByte(
      CP_UTF8, WC_ERR_INVALID_CHARS, utf16_string,
      input_length, utf8_string.data(), target_length, nullptr, nullptr);
  if (converted_length == 0) {
    return std::string();
  }
  return utf8_string;
}

void InitNativeLogger() {
  if (!g_log_cs_ready) {
    ::InitializeCriticalSection(&g_log_cs);
    g_log_cs_ready = true;
  }
  ::EnterCriticalSection(&g_log_cs);
  EnsureLogPath();
  RotateIfTooLarge();
  ::LeaveCriticalSection(&g_log_cs);
}

void NativeLog(const char* level, const std::string& message) {
  if (!g_log_cs_ready) {
    InitNativeLogger();
  }
  ::EnterCriticalSection(&g_log_cs);
  EnsureLogPath();
  WriteLineRaw(level, message);
  ::LeaveCriticalSection(&g_log_cs);
}

void InstallNativeCrashHandler() {
  ::SetUnhandledExceptionFilter(NativeUnhandledExceptionFilter);
}

std::wstring GetZiEnvVarW(const wchar_t* name) {
  if (name == nullptr) return {};
  DWORD needed = ::GetEnvironmentVariableW(name, nullptr, 0);
  if (needed == 0) return {};
  std::wstring buf(needed, L'\0');
  DWORD got = ::GetEnvironmentVariableW(name, buf.data(), needed);
  if (got == 0 || got >= needed) return {};
  buf.resize(got);
  while (!buf.empty() && (buf.back() == L' ' || buf.back() == L'\t')) buf.pop_back();
  return buf;
}

std::wstring GetZiAgentInstanceW() {
  std::wstring raw = GetZiEnvVarW(L"ZIAGENT_INSTANCE");
  std::wstring clean;
  for (wchar_t ch : raw) {
    if ((ch >= L'a' && ch <= L'z') || (ch >= L'A' && ch <= L'Z') ||
        (ch >= L'0' && ch <= L'9') || ch == L'-' || ch == L'_') {
      clean.push_back(ch);
    }
  }
  if (clean.empty() || clean == L"prod" || clean == L"default") return {};
  return clean;
}

std::wstring GetZiAgentHomeW() {
  std::wstring explicit_home = GetZiEnvVarW(L"ZIAGENT_HOME");
  if (!explicit_home.empty()) {
    while (explicit_home.size() > 3 &&
           (explicit_home.back() == L'\\' || explicit_home.back() == L'/')) {
      explicit_home.pop_back();
    }
    return explicit_home;
  }
  std::wstring base = GetZiEnvVarW(L"USERPROFILE");
  if (base.empty()) base = GetZiEnvVarW(L"HOME");
  if (base.empty()) return {};
  while (base.size() > 3 && (base.back() == L'\\' || base.back() == L'/')) {
    base.pop_back();
  }
  if (base.back() != L'\\' && base.back() != L'/') base.push_back(L'\\');
  return base + L".ziagent";
}

std::wstring GetZiAgentLocalDirW() {
  std::wstring explicit_dir = GetZiEnvVarW(L"ZIAGENT_LOCAL_DIR");
  if (!explicit_dir.empty()) return explicit_dir;
  std::wstring zi_home = GetZiAgentHomeW();
  if (zi_home.empty()) return {};
  std::wstring inst = GetZiAgentInstanceW();
  if (!inst.empty()) {
    return zi_home + L"\\instances\\" + inst + L"\\local";
  }
  return zi_home + L"\\local";
}

std::wstring GetZiAgentLogsDirW() {
  std::wstring explicit_dir = GetZiEnvVarW(L"ZIAGENT_LOGS_DIR");
  if (!explicit_dir.empty()) return explicit_dir;
  std::wstring zi_home = GetZiAgentHomeW();
  if (zi_home.empty()) return {};
  std::wstring inst = GetZiAgentInstanceW();
  if (!inst.empty()) {
    return zi_home + L"\\instances\\" + inst + L"\\logs";
  }
  return zi_home + L"\\logs";
}
