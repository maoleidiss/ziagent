#include <flutter/dart_project.h>
#include <flutter/flutter_view_controller.h>
#include <windows.h>

#include <cstdio>
#include <cstring>

#include "flutter_window.h"
#include "preview_native.h"
#include "utils.h"

namespace {

std::wstring SanitizeInstanceKey(const std::string& raw) {
  std::wstring out;
  for (unsigned char c : raw) {
    if ((c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') ||
        (c >= '0' && c <= '9') || c == '-' || c == '_') {
      out.push_back(static_cast<wchar_t>(c));
    }
  }
  if (out == L"prod" || out == L"default") out.clear();
  return out;
}

std::wstring CurrentExeDirLower() {
  wchar_t path[MAX_PATH] = {};
  DWORD len = ::GetModuleFileNameW(nullptr, path, MAX_PATH);
  if (len == 0 || len >= MAX_PATH) return {};
  std::wstring s(path, len);
  size_t slash = s.find_last_of(L"\\/");
  if (slash != std::wstring::npos) s.resize(slash);
  for (wchar_t& ch : s) ch = static_cast<wchar_t>(towlower(ch));
  return s;
}

std::wstring GetEnvInstanceKey() {
  wchar_t buf[128] = {};
  DWORD n = ::GetEnvironmentVariableW(L"ZIAGENT_INSTANCE", buf, 128);
  if (n == 0 || n >= 128) return {};
  std::wstring out(buf, n);
  if (out == L"prod" || out == L"default") return {};
  return out;
}

std::wstring BuildInstanceMessageName(const wchar_t* prefix,
                                      const std::wstring& inst) {
  return inst.empty() ? std::wstring(prefix) : (std::wstring(prefix) + L"_" + inst);
}

HWND FindExistingZiAgentWindow(const std::wstring& exe_dir_lower,
                               const std::wstring& activate_msg_name) {
  struct Search {
    HWND found = nullptr;
    std::wstring exe_dir;
    std::wstring inst_prop;
  } ctx{nullptr, exe_dir_lower, activate_msg_name};
  ::EnumWindows(
      [](HWND hwnd, LPARAM lp) -> BOOL {
        auto* s = reinterpret_cast<Search*>(lp);
        wchar_t cls[64] = {};
        if (::GetClassNameW(hwnd, cls, 64) == 0) return TRUE;
        if (wcscmp(cls, L"FLUTTER_RUNNER_WIN32_WINDOW") != 0) return TRUE;
        DWORD pid = 0;
        ::GetWindowThreadProcessId(hwnd, &pid);
        if (pid == 0 || pid == ::GetCurrentProcessId()) return TRUE;
        HANDLE proc = ::OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, FALSE, pid);
        if (!proc) return TRUE;
        wchar_t path[MAX_PATH] = {};
        DWORD len = MAX_PATH;
        bool match = false;
        if (::QueryFullProcessImageNameW(proc, 0, path, &len) && len > 0) {
          std::wstring p(path, len);
          size_t slash = p.find_last_of(L"\\/");
          std::wstring name = slash != std::wstring::npos ? p.substr(slash + 1) : p;
          std::wstring dir = slash != std::wstring::npos ? p.substr(0, slash) : std::wstring();
          for (wchar_t& ch : dir) ch = static_cast<wchar_t>(towlower(ch));
          if (_wcsicmp(name.c_str(), L"ziagent_desktop.exe") == 0 &&
              (s->exe_dir.empty() || dir == s->exe_dir)) {
            match = true;
          }
        }
        ::CloseHandle(proc);
        if (match) {
          s->found = hwnd;
          return FALSE;
        }
        return TRUE;
      },
      reinterpret_cast<LPARAM>(&ctx));
  return ctx.found;
}

bool FileExistsW(const std::wstring& path) {
  DWORD attr = ::GetFileAttributesW(path.c_str());
  return attr != INVALID_FILE_ATTRIBUTES && (attr & FILE_ATTRIBUTE_DIRECTORY) == 0;
}

std::wstring StripTrailingSlashes(std::wstring s) {
  while (s.size() > 3 && (s.back() == L'\\' || s.back() == L'/')) {
    s.pop_back();
  }
  if (s.size() == 3 && s[1] == L':' && (s[2] == L'\\' || s[2] == L'/')) {
    s.pop_back();
    s.push_back(L'.');
  }
  return s;
}

bool TryApplyPendingOnStartup(const std::wstring& exe_dir_lower,
                              const std::wstring& mutex_name,
                              const std::wstring& activate_name) {
  static constexpr wchar_t kSuffix[] = L"\\.ziagent\\desktop\\current";
  const size_t suf_len = wcslen(kSuffix);
  if (exe_dir_lower.size() <= suf_len ||
      exe_dir_lower.compare(exe_dir_lower.size() - suf_len, suf_len, kSuffix) != 0) {
    return false;
  }
  HANDLE existing_mutex = ::OpenMutexW(SYNCHRONIZE, FALSE, mutex_name.c_str());
  if (existing_mutex != nullptr) {
    ::CloseHandle(existing_mutex);
    return false;
  }
  if (FindExistingZiAgentWindow(exe_dir_lower, activate_name) != nullptr) {
    return false;
  }
  HANDLE apply_mutex = ::OpenMutexW(SYNCHRONIZE, FALSE, L"Local\\ZiAgentDesktopPendingApply_v1");
  if (apply_mutex != nullptr) {
    ::CloseHandle(apply_mutex);
    NativeLog("INFO", "TryApplyPendingOnStartup: pending apply already in progress");
    return true;
  }
  wchar_t current_exe[MAX_PATH] = {};
  DWORD len = ::GetModuleFileNameW(nullptr, current_exe, MAX_PATH);
  if (len == 0 || len >= MAX_PATH) return false;
  std::wstring current_dir(current_exe, len);
  size_t slash = current_dir.find_last_of(L"\\/");
  if (slash == std::wstring::npos) return false;
  current_dir.resize(slash);
  size_t parent_slash = current_dir.find_last_of(L"\\/");
  if (parent_slash == std::wstring::npos) return false;
  std::wstring desktop_home = current_dir.substr(0, parent_slash);
  std::wstring pending_dir = desktop_home + L"\\pending";
  std::wstring pending_manifest = pending_dir + L"\\.ziagent-version.json";
  std::wstring pending_exe = pending_dir + L"\\ziagent_desktop.exe";
  std::wstring apply_script = pending_dir + L"\\apply-pending.ps1";
  if (!FileExistsW(pending_manifest) || !FileExistsW(pending_exe) || !FileExistsW(apply_script)) {
    return false;
  }
  std::wstring zi_home = GetZiAgentHomeW();
  if (zi_home.empty()) return false;
  std::wstring logs_dir = GetZiAgentLogsDirW();
  std::wstring local_dir = GetZiAgentLocalDirW();
  if (logs_dir.empty() || local_dir.empty()) return false;
  std::wstring log_file = StripTrailingSlashes(logs_dir) + L"\\updater.log";

  wchar_t cwd_buf[MAX_PATH] = {};
  DWORD cwd_len = ::GetCurrentDirectoryW(MAX_PATH, cwd_buf);
  if (cwd_len > 0 && cwd_len < MAX_PATH) {
    _wputenv_s(L"ZIAGENT_LAUNCH_CWD", cwd_buf);
  }

  wchar_t win_dir[MAX_PATH] = {};
  DWORD wn = ::GetWindowsDirectoryW(win_dir, MAX_PATH);
  if (wn == 0 || wn >= MAX_PATH) return false;
  std::wstring ps_exe(win_dir, wn);
  if (!ps_exe.empty() && ps_exe.back() != L'\\') ps_exe.push_back(L'\\');
  ps_exe += L"System32\\WindowsPowerShell\\v1.0\\powershell.exe";
  if (!FileExistsW(ps_exe)) return false;

  wchar_t pid_buf[32] = {};
  std::swprintf(pid_buf, 32, L"%lu", static_cast<unsigned long>(::GetCurrentProcessId()));
  std::wstring cmd = L"\"" + ps_exe +
      L"\" -NoProfile -NonInteractive -ExecutionPolicy Bypass -WindowStyle Hidden -File \"" +
      apply_script + L"\" -WaitPid " + pid_buf +
      L" -CurrentDir \"" + StripTrailingSlashes(current_dir) +
      L"\" -PendingDir \"" + StripTrailingSlashes(pending_dir) +
      L"\" -LogFile \"" + StripTrailingSlashes(log_file) +
      L"\" -LocalDir \"" + StripTrailingSlashes(local_dir) + L"\"";
  STARTUPINFOW si{};
  si.cb = sizeof(si);
  si.dwFlags = STARTF_USESHOWWINDOW;
  si.wShowWindow = SW_HIDE;
  PROCESS_INFORMATION pi{};
  std::vector<wchar_t> mut_cmd(cmd.begin(), cmd.end());
  mut_cmd.push_back(L'\0');
  NativeLog("INFO", "TryApplyPendingOnStartup: launching apply-pending.ps1");
  // Do NOT pass DETACHED_PROCESS to powershell.exe: without a console, ConsoleHost
  // exits 0 immediately without executing -File. CREATE_NO_WINDOW keeps it hidden.
  if (!::CreateProcessW(ps_exe.c_str(), mut_cmd.data(), nullptr, nullptr, FALSE,
                        CREATE_NO_WINDOW, nullptr,
                        desktop_home.c_str(), &si, &pi)) {
    NativeLog("ERROR", "TryApplyPendingOnStartup: CreateProcessW failed err=" +
                           std::to_string(::GetLastError()));
    return false;
  }
  DWORD wait_rc = ::WaitForSingleObject(pi.hProcess, 150);
  if (wait_rc == WAIT_OBJECT_0) {
    DWORD exit_code = 0;
    ::GetExitCodeProcess(pi.hProcess, &exit_code);
    NativeLog("ERROR", "TryApplyPendingOnStartup: helper exited prematurely code=" +
                           std::to_string(exit_code));
    ::CloseHandle(pi.hThread);
    ::CloseHandle(pi.hProcess);
    return false;
  }
  ::CloseHandle(pi.hThread);
  ::CloseHandle(pi.hProcess);
  return true;
}

}  // namespace

int APIENTRY wWinMain(_In_ HINSTANCE instance, _In_opt_ HINSTANCE prev,
                      _In_ wchar_t *command_line, _In_ int show_command) {
  if (!::AttachConsole(ATTACH_PARENT_PROCESS) && ::IsDebuggerPresent()) {
    CreateAndAttachConsole();
  }

  ::CoInitializeEx(nullptr, COINIT_APARTMENTTHREADED);

  flutter::DartProject project(L"data");
  std::vector<std::string> command_line_arguments = GetCommandLineArguments();

  // Always lock to Skia + SwiftShader software compositor for low memory (<60 MB idle)
  // and complete immunity to ANGLE D3D11 driver heap/SwapChain crashes. Do NOT switch
  // the main window to WARP/D3D11 (the v0.44.1 experiment): ANGLE adapter enumeration
  // loads the physical vendor UMD (amdxx64.dll) and crashed the raster thread with
  // ACCESS_VIOLATION within seconds of every launch on driver u0206168. Web previews
  // embedded in the main window may stay blank under SwiftShader; GPU preview
  // windows (separate processes, --gpu-preview) keep the d3d11 opt-in.
  bool allow_a11y = false;
  bool allow_new_window = false;
  bool gpu_preview = false;
  bool web_preview = false;
  bool pending_applied = false;
  std::string cli_instance;
  std::string cli_local_dir;
  for (size_t i = 0; i < command_line_arguments.size(); ++i) {
    const auto& arg = command_line_arguments[i];
    if (arg == "--enable-a11y") {
      allow_a11y = true;
    } else if (arg == "--gpu-preview") {
      gpu_preview = true;
    } else if (arg.rfind("--open-preview=", 0) == 0) {
      web_preview = arg == "--open-preview=browser" || arg == "--open-preview=game";
    } else if (arg == "--new-window") {
      allow_new_window = true;
    } else if (arg == "--pending-applied") {
      pending_applied = true;
    } else if (arg.rfind("--instance=", 0) == 0) {
      cli_instance = arg.substr(11);
    } else if (arg == "--instance" && i + 1 < command_line_arguments.size()) {
      cli_instance = command_line_arguments[++i];
    } else if (arg.rfind("--local-dir=", 0) == 0) {
      cli_local_dir = arg.substr(12);
    } else if (arg == "--local-dir" && i + 1 < command_line_arguments.size()) {
      cli_local_dir = command_line_arguments[++i];
    }
  }
  std::wstring inst_key = !cli_instance.empty() ? SanitizeInstanceKey(cli_instance) : GetEnvInstanceKey();
  if (!inst_key.empty()) {
    _wputenv_s(L"ZIAGENT_INSTANCE", inst_key.c_str());
  }
  if (!cli_local_dir.empty()) {
    int wlen = ::MultiByteToWideChar(CP_UTF8, 0, cli_local_dir.c_str(), -1, nullptr, 0);
    if (wlen > 1) {
      std::wstring wdir(static_cast<size_t>(wlen - 1), L'\0');
      ::MultiByteToWideChar(CP_UTF8, 0, cli_local_dir.c_str(), -1, wdir.data(), wlen - 1);
      _wputenv_s(L"ZIAGENT_LOCAL_DIR", wdir.c_str());
    }
  }

  std::wstring exe_dir_lower = CurrentExeDirLower();
  std::wstring activate_name = BuildInstanceMessageName(L"ZiAgentDesktopActivate", inst_key);
  std::wstring mutex_name = inst_key.empty()
      ? L"Local\\ZiAgentDesktopSingleInstance_v1"
      : (L"Local\\ZiAgentDesktopSingleInstance_v1_" + inst_key);

  if (inst_key.empty() && !allow_new_window && !pending_applied &&
      TryApplyPendingOnStartup(exe_dir_lower, mutex_name, activate_name)) {
    ::CoUninitialize();
    return EXIT_SUCCESS;
  }

  HANDLE single_instance_mutex = nullptr;
  if (!allow_new_window) {
    single_instance_mutex = ::CreateMutexW(nullptr, FALSE, mutex_name.c_str());
    if (single_instance_mutex != nullptr &&
        ::GetLastError() == ERROR_ALREADY_EXISTS) {
      HWND existing = FindExistingZiAgentWindow(exe_dir_lower, activate_name);
      for (int retry = 0; existing == nullptr && retry < 25; ++retry) {
        ::Sleep(80);
        existing = FindExistingZiAgentWindow(exe_dir_lower, activate_name);
      }
      if (existing != nullptr) {
        UINT activate_msg = ::RegisterWindowMessageW(activate_name.c_str());
        ::AllowSetForegroundWindow(ASFW_ANY);
        ::PostMessageW(existing, activate_msg, 0, 0);
        ::CloseHandle(single_instance_mutex);
        ::CoUninitialize();
        return EXIT_SUCCESS;
      }
    }
  }

  InitNativeLogger();
  InstallNativeCrashHandler();

  // Even a stray --gpu-preview must never enable D3D11 in the main window.
  gpu_preview = gpu_preview && allow_new_window && web_preview;
  if (gpu_preview) {
    _putenv_s("ANGLE_DEFAULT_PLATFORM", "d3d11");
  } else {
    _putenv_s("ANGLE_DEFAULT_PLATFORM", "swiftshader");
  }

  {
    char msg[224];
    std::snprintf(msg, sizeof(msg),
                  "startup pid=%lu renderer=%s allow_a11y=%d secondary=%d",
                  static_cast<unsigned long>(::GetCurrentProcessId()),
                  gpu_preview ? "gpu-d3d11" : "swiftshader",
                  allow_a11y ? 1 : 0, allow_new_window ? 1 : 0);
    NativeLog("INFO", msg);
  }

  project.set_dart_entrypoint_arguments(std::move(command_line_arguments));
  project.set_impeller_switch(flutter::ImpellerSwitch::Disabled);
  project.set_gpu_preference(flutter::GpuPreference::LowPowerPreference);
  project.set_ui_thread_policy(flutter::UIThreadPolicy::RunOnPlatformThread);

  auto count_existing_windows = [&exe_dir_lower]() -> int {
    int count = 0;
    struct CountCtx {
      int* count;
      const std::wstring* exe_dir;
    } ctx{&count, &exe_dir_lower};
    ::EnumWindows(
        [](HWND hwnd, LPARAM lp) -> BOOL {
          auto* c = reinterpret_cast<CountCtx*>(lp);
          wchar_t cls[64] = {};
          if (::GetClassNameW(hwnd, cls, 64) == 0 ||
              wcscmp(cls, L"FLUTTER_RUNNER_WIN32_WINDOW") != 0) {
            return TRUE;
          }
          DWORD pid = 0;
          ::GetWindowThreadProcessId(hwnd, &pid);
          if (pid == 0 || pid == ::GetCurrentProcessId()) return TRUE;
          HANDLE proc = ::OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, FALSE, pid);
          if (!proc) return TRUE;
          wchar_t path[MAX_PATH] = {};
          DWORD len = MAX_PATH;
          if (::QueryFullProcessImageNameW(proc, 0, path, &len) && len > 0) {
            std::wstring p(path, len);
            size_t slash = p.find_last_of(L"\\/");
            std::wstring name = slash != std::wstring::npos ? p.substr(slash + 1) : p;
            std::wstring dir = slash != std::wstring::npos ? p.substr(0, slash) : std::wstring();
            for (wchar_t& ch : dir) ch = static_cast<wchar_t>(towlower(ch));
            if (_wcsicmp(name.c_str(), L"ziagent_desktop.exe") == 0 &&
                (c->exe_dir->empty() || dir == *c->exe_dir)) {
              ++(*c->count);
            }
          }
          ::CloseHandle(proc);
          return TRUE;
        },
        reinterpret_cast<LPARAM>(&ctx));
    return count;
  };

  unsigned int cascade = allow_new_window ? static_cast<unsigned int>((count_existing_windows() % 6) * 32) : 0;
  FlutterWindow window(project, allow_a11y, allow_new_window);
  Win32Window::Point origin(60 + cascade, 40 + cascade);
  Win32Window::Size size(allow_new_window ? 1180 : 1260, allow_new_window ? 760 : 800);
  std::wstring title = inst_key.empty() ? L"ZiAgent" : (L"ZiAgent [" + inst_key + L"]");
  if (!window.Create(title, origin, size, !allow_new_window)) {
    NativeLog("ERROR", "window.Create failed");
    ShutdownPdfWorkerNative();
    if (single_instance_mutex) ::CloseHandle(single_instance_mutex);
    ::CoUninitialize();
    return EXIT_FAILURE;
  }
  window.SetQuitOnClose(true);

  ::MSG msg;
  while (::GetMessage(&msg, nullptr, 0, 0)) {
    ::TranslateMessage(&msg);
    ::DispatchMessage(&msg);
  }

  NativeLog("INFO", "shutdown clean");
  ShutdownPdfWorkerNative();
  if (single_instance_mutex) ::CloseHandle(single_instance_mutex);
  ::CoUninitialize();
  return EXIT_SUCCESS;
}
