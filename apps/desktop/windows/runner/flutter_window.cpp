#include "flutter_window.h"

#include <commctrl.h>
#include <dwmapi.h>
#include <flutter/standard_method_codec.h>
#include <flutter_windows.h>
#include <shellapi.h>
#include <shlobj.h>
#include <shobjidl.h>
#include <gdiplus.h>
#include <imm.h>
#include <tlhelp32.h>
#include <psapi.h>
#include <wrl/client.h>

#include <algorithm>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <optional>
#include <string>
#include <thread>
#include <vector>

#include "flutter/generated_plugin_registrant.h"
#include "resource.h"
#include "utils.h"

namespace {

constexpr UINT_PTR kChildViewSubclassId = 0x5A49;  // 'ZI'
constexpr UINT kTrayIconId = 0x5A49;
constexpr UINT kTrayCallbackMsg = WM_APP + 1;
constexpr UINT kPdfResultMsg = WM_APP + 2;
constexpr UINT kPdfInfoMsg = WM_APP + 3;
constexpr UINT kBackdropResultMsg = WM_APP + 4;
constexpr UINT_PTR kTrimTimerId = 0x5A49;
constexpr ULONG_PTR kCrossTabPingMagic = 0x5A495441;  // 'ZITA'
constexpr ULONG_PTR kCopyDataCrossTabHover = 0x5A490101;
constexpr ULONG_PTR kCopyDataCrossTabLeave = 0x5A490102;
constexpr ULONG_PTR kCopyDataCrossTabDrop = 0x5A490103;
constexpr ULONG_PTR kCopyDataCrossTabAck = 0x5A490104;
constexpr wchar_t kCrossPillClassName[] = L"ZiAgentCrossDragPillClass";

#pragma pack(push, 1)
struct CrossTabPacketHeader {
  int32_t sx;
  int32_t sy;
  uint32_t id_len;
  uint32_t json_len;
};

struct CrossTabAckPacket {
  uint8_t ok;
  char drag_id[127];
};
#pragma pack(pop)

void EnsureGdiplusStarted() {
  static bool started = false;
  if (!started) {
    Gdiplus::GdiplusStartupInput input;
    ULONG_PTR token = 0;
    if (Gdiplus::GdiplusStartup(&token, &input, nullptr) == Gdiplus::Ok) {
      started = true;
    }
  }
}

void RegisterCrossPillClass() {
  static bool registered = false;
  if (registered) return;
  WNDCLASSEXW wc{};
  wc.cbSize = sizeof(wc);
  wc.lpfnWndProc = ::DefWindowProcW;
  wc.hInstance = ::GetModuleHandleW(nullptr);
  wc.lpszClassName = kCrossPillClassName;
  ::RegisterClassExW(&wc);
  registered = true;
}

void AddRoundedRectPath(Gdiplus::GraphicsPath& path, float x, float y, float w, float h, float r) {
  float d = std::min(r * 2.0f, std::min(w, h));
  if (d <= 0.5f) {
    path.AddRectangle(Gdiplus::RectF(x, y, w, h));
    return;
  }
  path.AddArc(x, y, d, d, 180.0f, 90.0f);
  path.AddArc(x + w - d, y, d, d, 270.0f, 90.0f);
  path.AddArc(x + w - d, y + h - d, d, d, 0.0f, 90.0f);
  path.AddArc(x, y + h - d, d, d, 90.0f, 90.0f);
  path.CloseFigure();
}

bool SendCrossTabPacket(HWND sender, HWND target, ULONG_PTR dw_data,
                        int32_t sx, int32_t sy,
                        const std::string& drag_id,
                        const std::string& payload_json) {
  if (target == nullptr || !::IsWindow(target)) return false;
  CrossTabPacketHeader hdr{
      sx,
      sy,
      static_cast<uint32_t>(drag_id.size()),
      static_cast<uint32_t>(payload_json.size()),
  };
  std::vector<uint8_t> buf(sizeof(hdr) + drag_id.size() + payload_json.size());
  std::memcpy(buf.data(), &hdr, sizeof(hdr));
  if (!drag_id.empty()) {
    std::memcpy(buf.data() + sizeof(hdr), drag_id.data(), drag_id.size());
  }
  if (!payload_json.empty()) {
    std::memcpy(buf.data() + sizeof(hdr) + drag_id.size(), payload_json.data(), payload_json.size());
  }
  COPYDATASTRUCT cds{};
  cds.dwData = dw_data;
  cds.cbData = static_cast<DWORD>(buf.size());
  cds.lpData = buf.data();
  DWORD_PTR res = 0;
  LRESULT ok = ::SendMessageTimeoutW(target, WM_COPYDATA,
                                     reinterpret_cast<WPARAM>(sender),
                                     reinterpret_cast<LPARAM>(&cds),
                                     SMTO_ABORTIFHUNG, 350, &res);
  return ok != 0 && res == 1;
}

void SendCrossTabLeavePacket(HWND sender, HWND target) {
  if (target == nullptr || !::IsWindow(target)) return;
  COPYDATASTRUCT cds{};
  cds.dwData = kCopyDataCrossTabLeave;
  cds.cbData = 0;
  cds.lpData = nullptr;
  DWORD_PTR res = 0;
  ::SendMessageTimeoutW(target, WM_COPYDATA,
                        reinterpret_cast<WPARAM>(sender),
                        reinterpret_cast<LPARAM>(&cds),
                        SMTO_ABORTIFHUNG, 180, &res);
}

bool SendCrossTabAckPacket(HWND sender, HWND target, const std::string& drag_id, bool accepted) {
  if (target == nullptr || !::IsWindow(target)) return false;
  CrossTabAckPacket pkt{};
  pkt.ok = accepted ? 1 : 0;
  size_t copy_n = std::min(drag_id.size(), sizeof(pkt.drag_id) - 1);
  if (copy_n > 0) std::memcpy(pkt.drag_id, drag_id.data(), copy_n);
  COPYDATASTRUCT cds{};
  cds.dwData = kCopyDataCrossTabAck;
  cds.cbData = sizeof(pkt);
  cds.lpData = &pkt;
  DWORD_PTR res = 0;
  LRESULT ok = ::SendMessageTimeoutW(target, WM_COPYDATA,
                                     reinterpret_cast<WPARAM>(sender),
                                     reinterpret_cast<LPARAM>(&cds),
                                     SMTO_ABORTIFHUNG, 350, &res);
  return ok != 0 && res == 1;
}

struct PendingBackdropReply {
  std::unique_ptr<flutter::MethodResult<flutter::EncodableValue>> result;
  DesktopBackdropResult backdrop;
  double rect[4] = {0.0, 0.0, 1.0, 1.0};
};

bool ComputeNormalizedDesktopRect(HWND hwnd, double out[4], HMONITOR* out_mon = nullptr) {
  if (hwnd == nullptr || !::IsWindow(hwnd)) return false;
  HMONITOR mon = ::MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
  if (out_mon) *out_mon = mon;
  MONITORINFO mi{};
  mi.cbSize = sizeof(mi);
  if (!::GetMonitorInfoW(mon, &mi)) return false;
  RECT wr{};
  if (!::GetWindowRect(hwnd, &wr)) return false;
  double mw = static_cast<double>(mi.rcMonitor.right - mi.rcMonitor.left);
  double mh = static_cast<double>(mi.rcMonitor.bottom - mi.rcMonitor.top);
  if (mw < 1.0 || mh < 1.0) return false;
  out[0] = static_cast<double>(wr.left - mi.rcMonitor.left) / mw;
  out[1] = static_cast<double>(wr.top - mi.rcMonitor.top) / mh;
  out[2] = static_cast<double>(wr.right - wr.left) / mw;
  out[3] = static_cast<double>(wr.bottom - wr.top) / mh;
  return true;
}

std::wstring ResolveMonitorWallpaperPath(HWND hwnd) {
  HMONITOR mon = hwnd != nullptr
      ? ::MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST)
      : ::MonitorFromPoint(POINT{0, 0}, MONITOR_DEFAULTTOPRIMARY);
  MONITORINFO mi{};
  mi.cbSize = sizeof(mi);
  bool has_mon_rect = (mon != nullptr && ::GetMonitorInfoW(mon, &mi));

  Microsoft::WRL::ComPtr<IDesktopWallpaper> dw;
  if (SUCCEEDED(::CoCreateInstance(CLSID_DesktopWallpaper, nullptr,
                                   CLSCTX_ALL, IID_PPV_ARGS(&dw))) &&
      dw) {
    UINT count = 0;
    if (SUCCEEDED(dw->GetMonitorDevicePathCount(&count))) {
      for (UINT i = 0; i < count; ++i) {
        LPWSTR mid = nullptr;
        if (FAILED(dw->GetMonitorDevicePathAt(i, &mid)) || !mid) continue;
        RECT mrc{};
        bool matched = !has_mon_rect;
        if (has_mon_rect && SUCCEEDED(dw->GetMonitorRECT(mid, &mrc))) {
          matched = (mrc.left == mi.rcMonitor.left && mrc.top == mi.rcMonitor.top &&
                     mrc.right == mi.rcMonitor.right && mrc.bottom == mi.rcMonitor.bottom);
        }
        if (matched) {
          LPWSTR wp = nullptr;
          HRESULT hr = dw->GetWallpaper(mid, &wp);
          ::CoTaskMemFree(mid);
          if (SUCCEEDED(hr) && wp && wp[0] != L'\0') {
            std::wstring path(wp);
            ::CoTaskMemFree(wp);
            return path;
          }
          if (wp) ::CoTaskMemFree(wp);
          break;
        }
        ::CoTaskMemFree(mid);
      }
    }
    LPWSTR fallback = nullptr;
    if (SUCCEEDED(dw->GetWallpaper(nullptr, &fallback)) && fallback && fallback[0] != L'\0') {
      std::wstring path(fallback);
      ::CoTaskMemFree(fallback);
      return path;
    }
    if (fallback) ::CoTaskMemFree(fallback);
  }

  wchar_t spi_path[MAX_PATH] = {};
  if (::SystemParametersInfoW(SPI_GETDESKWALLPAPER, MAX_PATH, spi_path, 0) &&
      spi_path[0] != L'\0') {
    return std::wstring(spi_path);
  }
  return {};
}

struct PendingPdfReply {
  int64_t request_id = 0;
  PdfRenderResult rendered;
};

struct PendingPdfInfoReply {
  int64_t request_id = 0;
  PdfInfoResult info;
};

// PDF result file signal: deferred replies and pushes never reach Dart in
// this runner (measured), so native writes temp files and Dart polls them.
std::wstring ZiPdfTempPath(const std::string& leaf_ascii) {
  wchar_t buf[MAX_PATH] = {};
  const DWORD n = ::GetTempPathW(MAX_PATH, buf);
  std::wstring out;
  if (n > 0 && n < MAX_PATH) out.assign(buf, static_cast<size_t>(n));
  out += std::wstring(leaf_ascii.begin(), leaf_ascii.end());
  return out;
}

bool WritePdfBinaryFile(const std::wstring& path, const uint8_t* data, size_t len) {
  HANDLE h = ::CreateFileW(path.c_str(), GENERIC_WRITE, 0, nullptr, CREATE_ALWAYS, FILE_ATTRIBUTE_NORMAL, nullptr);
  if (h == INVALID_HANDLE_VALUE) return false;
  bool ok = true;
  if (len > 0) {
    DWORD written = 0;
    ok = ::WriteFile(h, data, static_cast<DWORD>(len), &written, nullptr) && written == len;
  }
  ::CloseHandle(h);
  return ok;
}

std::string PdfJsonEscape(const std::string& s) {
  std::string out;
  out.reserve(s.size() + 8);
  for (char c : s) {
    if (c == '"' || c == '\\') {
      out.push_back('\\');
      out.push_back(c);
    } else if (static_cast<unsigned char>(c) < 0x20) {
      out.push_back(' ');
    } else {
      out.push_back(c);
    }
  }
  return out;
}

constexpr UINT_PTR kExitTimerId = 0x5A4A;

constexpr UINT kCmdTrayToggleWindow = 4001;
constexpr UINT kCmdTrayNewSession = 4002;
constexpr UINT kCmdTraySettings = 4003;
constexpr UINT kCmdTrayOpenLogs = 4004;
constexpr UINT kCmdTrayRestartDaemon = 4005;
constexpr UINT kCmdTrayExitAll = 4006;
constexpr UINT kCmdTrayNewWindow = 4007;

std::string WideToUtf8(const std::wstring& w) {
  if (w.empty()) return {};
  int len = WideCharToMultiByte(CP_UTF8, 0, w.c_str(), -1, nullptr, 0, nullptr, nullptr);
  if (len <= 1) return {};
  std::string out(static_cast<size_t>(len - 1), '\0');
  WideCharToMultiByte(CP_UTF8, 0, w.c_str(), -1, out.data(), len - 1, nullptr, nullptr);
  return out;
}

std::wstring GetEnvVarW(const wchar_t* name) {
  return GetZiEnvVarW(name);
}

std::wstring GetInstanceKeyW() {
  return GetZiAgentInstanceW();
}

std::wstring BuildInstanceMsgName(const wchar_t* prefix) {
  std::wstring inst = GetInstanceKeyW();
  return inst.empty() ? std::wstring(prefix) : (std::wstring(prefix) + L"_" + inst);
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

std::wstring GetLocalDirWithTrailingSlash() {
  std::wstring dir = GetZiAgentLocalDirW();
  if (!dir.empty() && dir.back() != L'\\' && dir.back() != L'/') dir.push_back(L'\\');
  return dir;
}

std::wstring GetLogsDirPath() {
  return GetZiAgentLogsDirW();
}

bool ProcessImageNameMatches(DWORD pid, const wchar_t* expected_name,
                             const std::wstring* required_dir_lower = nullptr) {
  if (pid == 0 || pid == ::GetCurrentProcessId()) return false;
  HANDLE proc = ::OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, FALSE, pid);
  if (!proc) return false;
  wchar_t path[MAX_PATH] = {};
  DWORD len = MAX_PATH;
  bool ok = false;
  if (::QueryFullProcessImageNameW(proc, 0, path, &len) && len > 0) {
    std::wstring p(path, len);
    size_t slash = p.find_last_of(L"\\/");
    std::wstring name = slash != std::wstring::npos ? p.substr(slash + 1) : p;
    ok = (_wcsicmp(name.c_str(), expected_name) == 0);
    if (ok && required_dir_lower != nullptr && !required_dir_lower->empty()) {
      std::wstring dir = slash != std::wstring::npos ? p.substr(0, slash) : std::wstring();
      for (wchar_t& ch : dir) ch = static_cast<wchar_t>(towlower(ch));
      ok = (dir == *required_dir_lower);
    }
  }
  ::CloseHandle(proc);
  return ok;
}

void TerminateProcessTreeSafe(DWORD pid) {
  if (pid == 0 || pid == ::GetCurrentProcessId()) return;
  HANDLE snap = ::CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
  if (snap != INVALID_HANDLE_VALUE) {
    PROCESSENTRY32W pe{};
    pe.dwSize = sizeof(pe);
    if (::Process32FirstW(snap, &pe)) {
      do {
        if (pe.th32ParentProcessID == pid && pe.th32ProcessID != 0 &&
            pe.th32ProcessID != ::GetCurrentProcessId()) {
          TerminateProcessTreeSafe(pe.th32ProcessID);
        }
      } while (::Process32NextW(snap, &pe));
    }
    ::CloseHandle(snap);
  }
  if (HANDLE h = ::OpenProcess(PROCESS_TERMINATE | SYNCHRONIZE, FALSE, pid)) {
    ::TerminateProcess(h, 0);
    ::WaitForSingleObject(h, 400);
    ::CloseHandle(h);
  }
}

std::wstring Utf8ToWide(const std::string& s) {
  if (s.empty()) return {};
  int len = MultiByteToWideChar(CP_UTF8, 0, s.c_str(), static_cast<int>(s.size()), nullptr, 0);
  if (len <= 0) return {};
  std::wstring out(static_cast<size_t>(len), L'\0');
  MultiByteToWideChar(CP_UTF8, 0, s.c_str(), static_cast<int>(s.size()), out.data(), len);
  return out;
}

std::string ExtractJsonStringField(const std::string& json, const char* key) {
  std::string needle = std::string("\"") + key + "\"";
  size_t pos = json.find(needle);
  if (pos == std::string::npos) return {};
  size_t colon = json.find(':', pos + needle.size());
  if (colon == std::string::npos) return {};
  size_t quote = json.find('"', colon + 1);
  if (quote == std::string::npos) return {};
  std::string out;
  for (size_t i = quote + 1; i < json.size(); ++i) {
    char c = json[i];
    if (c == '\\' && i + 1 < json.size()) {
      out.push_back(json[++i]);
    } else if (c == '"') {
      return out;
    } else {
      out.push_back(c);
    }
  }
  return {};
}

void CleanupDaemonDiscoveryFiles(DWORD pid) {
  std::wstring local_dir = GetLocalDirWithTrailingSlash();
  if (local_dir.empty()) return;
  std::wstring short_sock = local_dir + L"d-" + std::to_wstring(pid) + L".sock";
  std::wstring legacy_sock = local_dir + L"daemon-" + std::to_wstring(pid) + L".sock";
  ::DeleteFileW(short_sock.c_str());
  ::DeleteFileW(legacy_sock.c_str());

  std::wstring disc = local_dir + L"daemon.json";
  HANDLE h = ::CreateFileW(disc.c_str(), GENERIC_READ,
                           FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                           nullptr, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, nullptr);
  if (h == INVALID_HANDLE_VALUE) return;
  char buf[8192] = {};
  DWORD read_bytes = 0;
  BOOL ok = ::ReadFile(h, buf, sizeof(buf) - 1, &read_bytes, nullptr);
  ::CloseHandle(h);
  if (!ok || read_bytes == 0) return;

  std::string json(buf, read_bytes);
  std::string needle = "\"pid\"";
  size_t pos = json.find(needle);
  if (pos == std::string::npos) return;
  size_t colon = json.find(':', pos + needle.size());
  if (colon == std::string::npos) return;
  size_t cur = colon + 1;
  while (cur < json.size() && (json[cur] == ' ' || json[cur] == '\t')) ++cur;
  char* end_ptr = nullptr;
  unsigned long parsed = std::strtoul(json.c_str() + cur, &end_ptr, 10);
  if (end_ptr != json.c_str() + cur && parsed == pid) {
    std::string sock_utf8 = ExtractJsonStringField(json, "unix_socket");
    if (!sock_utf8.empty()) {
      std::wstring actual_sock = Utf8ToWide(sock_utf8);
      if (!actual_sock.empty()) ::DeleteFileW(actual_sock.c_str());
    }
    ::DeleteFileW(disc.c_str());
  }
}

void TerminateManagedDaemon(DWORD pid) {
  if (pid == 0) {
    NativeLog("INFO", "TerminateManagedDaemon skipped: pid=0");
    return;
  }
  if (!ProcessImageNameMatches(pid, L"ziagent-daemon.exe")) {
    NativeLog("WARN", "TerminateManagedDaemon skipped: image mismatch for pid=" + std::to_string(pid));
    return;
  }
  NativeLog("INFO", "Stopping managed ziagent-daemon pid=" + std::to_string(pid));
  TerminateProcessTreeSafe(pid);
  CleanupDaemonDiscoveryFiles(pid);
}

std::wstring QuoteWin32Arg(const std::wstring& arg) {
  if (!arg.empty() && arg.find_first_of(L" \t\n\v\"") == std::wstring::npos) {
    return arg;
  }
  std::wstring out = L"\"";
  size_t backslashes = 0;
  for (wchar_t ch : arg) {
    if (ch == L'\\') {
      ++backslashes;
    } else if (ch == L'"') {
      out.append(backslashes * 2 + 1, L'\\');
      out.push_back(L'"');
      backslashes = 0;
    } else {
      if (backslashes > 0) {
        out.append(backslashes, L'\\');
        backslashes = 0;
      }
      out.push_back(ch);
    }
  }
  if (backslashes > 0) out.append(backslashes * 2, L'\\');
  out.push_back(L'"');
  return out;
}

bool SpawnSecondaryWindowProcess(const std::vector<std::string>& extra_args) {
  wchar_t exe_path[MAX_PATH] = {};
  DWORD n = ::GetModuleFileNameW(nullptr, exe_path, MAX_PATH);
  if (n == 0 || n >= MAX_PATH) return false;
  std::wstring cmd = QuoteWin32Arg(std::wstring(exe_path, n));
  bool has_flag = false;
  for (const auto& a : extra_args) {
    if (a == "--new-window") has_flag = true;
  }
  if (!has_flag) cmd += L" --new-window";
  for (const auto& a : extra_args) {
    cmd += L" ";
    cmd += QuoteWin32Arg(Utf8ToWide(a));
  }
  std::vector<wchar_t> cmd_buf(cmd.begin(), cmd.end());
  cmd_buf.push_back(L'\0');
  STARTUPINFOW si{};
  si.cb = sizeof(si);
  PROCESS_INFORMATION pi{};
  BOOL ok = ::CreateProcessW(exe_path, cmd_buf.data(), nullptr, nullptr, FALSE,
                             0, nullptr, nullptr, &si, &pi);
  if (!ok) {
    NativeLog("WARN", "SpawnSecondaryWindowProcess failed err=" + std::to_string(::GetLastError()));
    return false;
  }
  ::CloseHandle(pi.hThread);
  ::CloseHandle(pi.hProcess);
  return true;
}

void EnumOtherZiAgentWindows(std::function<void(HWND)> cb) {
  std::wstring exe_dir = CurrentExeDirLower();
  struct Ctx {
    std::function<void(HWND)>* fn;
    const std::wstring* exe_dir;
  } ctx{&cb, &exe_dir};
  ::EnumWindows(
      [](HWND hwnd, LPARAM lp) -> BOOL {
        wchar_t cls[64] = {};
        if (::GetClassNameW(hwnd, cls, 64) == 0) return TRUE;
        if (wcscmp(cls, L"FLUTTER_RUNNER_WIN32_WINDOW") != 0) return TRUE;
        DWORD pid = 0;
        ::GetWindowThreadProcessId(hwnd, &pid);
        if (pid == 0 || pid == ::GetCurrentProcessId()) return TRUE;
        auto* ctx = reinterpret_cast<Ctx*>(lp);
        if (ProcessImageNameMatches(pid, L"ziagent_desktop.exe", ctx->exe_dir)) {
          (*ctx->fn)(hwnd);
        }
        return TRUE;
      },
      reinterpret_cast<LPARAM>(&ctx));
}

bool HasOtherZiAgentWindow() {
  bool found = false;
  EnumOtherZiAgentWindows([&found](HWND) { found = true; });
  return found;
}

void TrimProcessMemory() {
  ::SetProcessWorkingSetSize(::GetCurrentProcess(), static_cast<SIZE_T>(-1),
                             static_cast<SIZE_T>(-1));
}

void OpenLogsFolder(HWND hwnd) {
  std::wstring logs = GetLogsDirPath();
  if (logs.empty()) return;
  size_t slash = logs.find_last_of(L"\\/");
  if (slash != std::wstring::npos && slash > 0) {
    ::CreateDirectoryW(logs.substr(0, slash).c_str(), nullptr);
  }
  ::CreateDirectoryW(logs.c_str(), nullptr);
  ::ShellExecuteW(hwnd, L"open", logs.c_str(), nullptr, nullptr, SW_SHOWNORMAL);
}

bool RevealInExplorer(HWND hwnd, const std::wstring& raw_path) {
  if (raw_path.empty()) return false;
  std::wstring path = raw_path;
  for (wchar_t& ch : path) {
    if (ch == L'/') ch = L'\\';
  }
  if (path.rfind(L"\\\\?\\", 0) == 0) {
    if (path.rfind(L"\\\\?\\UNC\\", 0) == 0) {
      path = L"\\\\" + path.substr(8);
    } else {
      path = path.substr(4);
    }
  }
  DWORD attrs = ::GetFileAttributesW(path.c_str());
  if (attrs != INVALID_FILE_ATTRIBUTES) {
    if ((attrs & FILE_ATTRIBUTE_DIRECTORY) != 0) {
      ::ShellExecuteW(hwnd, L"open", path.c_str(), nullptr, nullptr, SW_SHOWNORMAL);
      return true;
    }
    PIDLIST_ABSOLUTE pidl = ::ILCreateFromPathW(path.c_str());
    if (pidl != nullptr) {
      HRESULT hr = ::SHOpenFolderAndSelectItems(pidl, 0, nullptr, 0);
      ::ILFree(pidl);
      if (SUCCEEDED(hr)) return true;
    }
    std::wstring args = L"/select," + QuoteWin32Arg(path);
    ::ShellExecuteW(hwnd, L"open", L"explorer.exe", args.c_str(), nullptr, SW_SHOWNORMAL);
    return true;
  }
  size_t slash = path.find_last_of(L'\\');
  if (slash != std::wstring::npos && slash > 0) {
    std::wstring parent = path.substr(0, slash);
    DWORD p_attrs = ::GetFileAttributesW(parent.c_str());
    if (p_attrs != INVALID_FILE_ATTRIBUTES && (p_attrs & FILE_ATTRIBUTE_DIRECTORY) != 0) {
      ::ShellExecuteW(hwnd, L"open", parent.c_str(), nullptr, nullptr, SW_SHOWNORMAL);
      return true;
    }
  }
  return false;
}

// Read PNG / CF_DIB (converted to standard BMP bytes) or CF_HDROP file list from Windows clipboard.
flutter::EncodableValue ReadWindowsClipboardMedia(HWND hwnd) {
  flutter::EncodableMap result;
  if (!::OpenClipboard(hwnd)) {
    return flutter::EncodableValue(result);
  }
  static const UINT cf_png = ::RegisterClipboardFormatW(L"PNG");
  if (cf_png != 0 && ::IsClipboardFormatAvailable(cf_png)) {
    HANDLE handle = ::GetClipboardData(cf_png);
    if (handle != nullptr) {
      size_t png_size = ::GlobalSize(handle);
      const uint8_t* png = static_cast<const uint8_t*>(::GlobalLock(handle));
      if (png != nullptr && png_size > 0 && png_size <= 24u * 1024u * 1024u) {
        result[flutter::EncodableValue("png")] =
            flutter::EncodableValue(std::vector<uint8_t>(png, png + png_size));
      }
      if (png != nullptr) ::GlobalUnlock(handle);
    }
  }
  if (result.empty() && ::IsClipboardFormatAvailable(CF_DIB)) {
    HANDLE handle = ::GetClipboardData(CF_DIB);
    if (handle != nullptr) {
      size_t dib_size = ::GlobalSize(handle);
      const uint8_t* dib = static_cast<const uint8_t*>(::GlobalLock(handle));
      if (dib != nullptr && dib_size >= sizeof(BITMAPINFOHEADER)) {
        const auto* bih = reinterpret_cast<const BITMAPINFOHEADER*>(dib);
        if (bih->biSize >= sizeof(BITMAPINFOHEADER) && bih->biSize <= dib_size) {
          uint32_t palette = 0;
          if (bih->biBitCount <= 8) {
            palette = (bih->biClrUsed ? bih->biClrUsed : (1u << bih->biBitCount)) * 4u;
          } else if (bih->biSize == sizeof(BITMAPINFOHEADER) && bih->biCompression == BI_BITFIELDS) {
            palette = 12u;
          }
          uint32_t header_size = bih->biSize + palette;
          if (header_size <= dib_size && dib_size <= 64u * 1024u * 1024u) {
            uint32_t file_size = static_cast<uint32_t>(sizeof(BITMAPFILEHEADER) + dib_size);
            BITMAPFILEHEADER bfh{};
            bfh.bfType = 0x4D42;  // 'BM'
            bfh.bfSize = file_size;
            bfh.bfOffBits = static_cast<DWORD>(sizeof(BITMAPFILEHEADER) + header_size);
            std::vector<uint8_t> bmp(file_size);
            std::memcpy(bmp.data(), &bfh, sizeof(bfh));
            std::memcpy(bmp.data() + sizeof(bfh), dib, dib_size);
            result[flutter::EncodableValue("bmp")] = flutter::EncodableValue(bmp);
          }
        }
      }
      if (dib != nullptr) ::GlobalUnlock(handle);
    }
  }
  if (result.empty() && ::IsClipboardFormatAvailable(CF_HDROP)) {
    HDROP drop = static_cast<HDROP>(::GetClipboardData(CF_HDROP));
    if (drop != nullptr) {
      UINT count = ::DragQueryFileW(drop, 0xFFFFFFFF, nullptr, 0);
      flutter::EncodableList files;
      for (UINT i = 0; i < count && i < 16; ++i) {
        UINT chars = ::DragQueryFileW(drop, i, nullptr, 0);
        if (chars > 0) {
          std::wstring path(chars + 1, L'\0');
          ::DragQueryFileW(drop, i, path.data(), chars + 1);
          path.resize(chars);
          files.emplace_back(WideToUtf8(path));
        }
      }
      if (!files.empty()) {
        result[flutter::EncodableValue("files")] = flutter::EncodableValue(files);
      }
    }
  }
  ::CloseClipboard();
  return flutter::EncodableValue(result);
}

}  // namespace

FlutterWindow::FlutterWindow(const flutter::DartProject& project,
                             bool allow_a11y,
                             bool is_secondary_window)
    : project_(project),
      allow_a11y_(allow_a11y),
      is_secondary_window_(is_secondary_window) {}

FlutterWindow::~FlutterWindow() {}

std::optional<LRESULT> FlutterWindow::HandleKeyboardLayoutTakeover(
    HWND hwnd, UINT message, WPARAM wparam, LPARAM lparam) {
  // Keyboard takeover shared by the top-level window proc and the
  // FLUTTERVIEW child subclass proc (keyboard focus normally lives on the
  // child view, so intercepting only the top level never fires while
  // typing into a text field).
  //
  // Two remote-injection shapes are handled:
  //
  // 1. VK_PACKET unicode packets (UU remote phone keyboard): SendInput with
  //    KEYEVENTF_UNICODE delivers WM_KEYDOWN/VK_PACKET (scan code 0, the
  //    character is not in the message) followed by WM_CHAR carrying the
  //    character. The active IME (e.g. Microsoft Pinyin in native mode)
  //    intercepts that WM_CHAR into its composition before it reaches this
  //    window, and the engine ends up inserting mangled letters ("j"
  //    becomes "q") while other apps that read WM_CHAR directly stay
  //    correct. On a packet keydown we therefore detach the IME context
  //    for this window, swallow the packet, and let the following WM_CHAR
  //    reach the engine untouched (the context is restored as soon as
  //    WM_CHAR is dispatched, i.e. after IME interception has passed). If
  //    a TSF IME ignores the detach and still composes, the literal
  //    composition is captured and forwarded to Dart instead of letting
  //    candidate conversion rewrite English letters.
  //
  // 2. Layout drift on ordinary virtual keys: the engine translates keys
  //    with the layout captured at startup; once the system layout
  //    switches, characters come out wrong while other Win32 apps stay
  //    correct. When the current layout differs from startup (or yields a
  //    different char), swallow keydown+char and forward the char
  //    re-translated with the current layout. Otherwise watch: compare the
  //    incoming WM_CHAR against the current-layout translation and only
  //    replace it on mismatch. An IME that is composing or converting
  //    (native/CJK mode) is never touched for ordinary keys; English mode
  //    passes letters through untouched so it is not blocked.
  auto send_remote_text = [&](const std::wstring& wide) {
    if (wide.empty() || !window_channel_) return;
    std::string utf8;
    for (size_t i = 0; i < wide.size();) {
      wchar_t wc = wide[i];
      char32_t cp = 0;
      if (wc >= 0xD800 && wc <= 0xDBFF && i + 1 < wide.size() &&
          wide[i + 1] >= 0xDC00 && wide[i + 1] <= 0xDFFF) {
        cp = 0x10000 + ((static_cast<char32_t>(wc) & 0x3FF) << 10) +
             (static_cast<char32_t>(wide[i + 1]) & 0x3FF);
        i += 2;
      } else {
        cp = static_cast<char32_t>(wc);
        i += 1;
      }
      if (cp < 0x80) {
        utf8.push_back(static_cast<char>(cp));
      } else if (cp < 0x800) {
        utf8.push_back(static_cast<char>(0xC0 | (cp >> 6)));
        utf8.push_back(static_cast<char>(0x80 | (cp & 0x3F)));
      } else if (cp < 0x10000) {
        utf8.push_back(static_cast<char>(0xE0 | (cp >> 12)));
        utf8.push_back(static_cast<char>(0x80 | ((cp >> 6) & 0x3F)));
        utf8.push_back(static_cast<char>(0x80 | (cp & 0x3F)));
      } else {
        utf8.push_back(static_cast<char>(0xF0 | (cp >> 18)));
        utf8.push_back(static_cast<char>(0x80 | ((cp >> 12) & 0x3F)));
        utf8.push_back(static_cast<char>(0x80 | ((cp >> 6) & 0x3F)));
        utf8.push_back(static_cast<char>(0x80 | (cp & 0x3F)));
      }
    }
    if (!utf8.empty()) {
      window_channel_->InvokeMethod(
          "remoteKeyboardChar",
          std::make_unique<flutter::EncodableValue>(utf8));
    }
  };
  auto restore_ime_context = [&]() {
    if (packet_detached_) {
      if (packet_saved_ime_ != nullptr && hwnd != nullptr && ::IsWindow(hwnd)) {
        ::ImmAssociateContext(hwnd, packet_saved_ime_);
      }
      packet_saved_ime_ = nullptr;
      packet_detached_ = false;
    }
  };
  auto clear_packet_state = [&]() {
    restore_ime_context();
    packet_pending_ = false;
    packet_forwarded_.clear();
  };

  if (message == WM_KILLFOCUS || message == WM_INPUTLANGCHANGE ||
      message == WM_NCDESTROY) {
    keyboard_layout_pending_.clear();
    keyboard_drift_logged_ = false;
    clear_packet_state();
    return std::nullopt;
  }

  // --- VK_PACKET unicode packets (UU remote) ---
  if (message == WM_KEYDOWN && wparam == VK_PACKET) {
    if (!packet_detached_ && hwnd != nullptr) {
      HIMC prev = ::ImmAssociateContext(hwnd, nullptr);
      if (prev != nullptr) {
        packet_saved_ime_ = prev;
        packet_detached_ = true;
      }
    }
    if (!packet_pending_) packet_forwarded_.clear();
    packet_pending_ = true;
    packet_tick_ms_ = ::GetTickCount64();
    return static_cast<LRESULT>(TRUE);
  }
  if ((message == WM_KEYUP || message == WM_SYSKEYDOWN ||
       message == WM_SYSKEYUP) &&
      wparam == VK_PACKET) {
    return static_cast<LRESULT>(TRUE);
  }
  if (packet_detached_ && message != WM_CHAR &&
      message != WM_IME_COMPOSITION && message != WM_IME_ENDCOMPOSITION &&
      ::GetTickCount64() - packet_tick_ms_ > 200) {
    // Safety: WM_CHAR never arrived; restore the IME context.
    clear_packet_state();
  }

  if (message == WM_IME_COMPOSITION) {
    if (!packet_pending_) return std::nullopt;
    HWND ime_hwnd = hwnd != nullptr ? hwnd : GetHandle();
    HIMC himc = ime_hwnd != nullptr ? ::ImmGetContext(ime_hwnd) : nullptr;
    if (himc == nullptr) return static_cast<LRESULT>(TRUE);
    auto read_composition = [&](DWORD type) -> std::wstring {
      LONG bytes = ::ImmGetCompositionStringW(himc, type, nullptr, 0);
      if (bytes <= 0) return {};
      std::wstring text(static_cast<size_t>(bytes / sizeof(wchar_t)), L'\0');
      ::ImmGetCompositionStringW(himc, type, text.data(), bytes);
      return text;
    };
    std::wstring comp = read_composition(GCS_COMPSTR);
    if (comp.size() > packet_forwarded_.size() &&
        comp.compare(0, packet_forwarded_.size(), packet_forwarded_) == 0) {
      send_remote_text(comp.substr(packet_forwarded_.size()));
      packet_forwarded_ = comp;
    }
    if ((lparam & GCS_RESULTSTR) != 0) {
      std::wstring result = read_composition(GCS_RESULTSTR);
      if (packet_forwarded_.empty() && !result.empty()) {
        send_remote_text(result);
      }
    }
    ::ImmReleaseContext(ime_hwnd, himc);
    return static_cast<LRESULT>(TRUE);
  }
  if (message == WM_IME_ENDCOMPOSITION) {
    if (!packet_pending_) return std::nullopt;
    clear_packet_state();
    return static_cast<LRESULT>(TRUE);
  }

  // --- Ordinary virtual keys: layout-drift takeover / watch ---
  if (message == WM_KEYDOWN) {
    UINT vk = static_cast<UINT>(wparam);
    bool printable_vk = (vk >= '0' && vk <= '9') || (vk >= 'A' && vk <= 'Z') ||
                        (vk >= VK_NUMPAD0 && vk <= VK_NUMPAD9) ||
                        (vk >= VK_OEM_1 && vk <= VK_OEM_8) || vk == VK_OEM_102 ||
                        vk == VK_SPACE;
    if (!printable_vk) return std::nullopt;
    BYTE kb_state[256] = {};
    ::GetKeyboardState(kb_state);
    bool no_mods = !(kb_state[VK_CONTROL] & 0x80) && !(kb_state[VK_MENU] & 0x80) &&
                   !(kb_state[VK_LWIN] & 0x80) && !(kb_state[VK_RWIN] & 0x80);
    if (!no_mods) return std::nullopt;
    HWND ime_hwnd = hwnd != nullptr ? hwnd
                    : (child_view_hwnd_ != nullptr ? child_view_hwnd_ : GetHandle());
    bool composing_now = false;
    bool ime_converts = false;
    if (HIMC himc = ::ImmGetContext(ime_hwnd)) {
      composing_now = ::ImmGetCompositionStringW(himc, GCS_COMPSTR, nullptr, 0) > 0;
      DWORD conversion = 0;
      DWORD sentence = 0;
      ime_converts =
          ::ImmGetConversionStatus(himc, &conversion, &sentence) != FALSE &&
          (conversion & IME_CMODE_NATIVE) != 0;
      ::ImmReleaseContext(ime_hwnd, himc);
    }
    // 组字进行中保持原有行为完全不接管；布局漂移在下方先行判定：
    // 输入法转换模式仅在布局未漂移时跳过，漂移时英文直通字符需在 WM_CHAR 校正（见下方）。
    if (composing_now) return std::nullopt;
    HKL current_layout = ::GetKeyboardLayout(0);
    UINT scan_code = static_cast<UINT>((lparam >> 16) & 0xFF);
    auto translate = [&](HKL layout, wchar_t& out) -> bool {
      for (UINT sc : {scan_code, 0u}) {
        BYTE state_copy[256];
        std::memcpy(state_copy, kb_state, sizeof(state_copy));
        wchar_t buf[4] = {};
        int translated = ::ToUnicodeEx(vk, sc, state_copy, buf, 4, 0, layout);
        if (translated == 1 && buf[0] >= 0x20 && buf[0] != 0x7F) {
          out = buf[0];
          return true;
        }
      }
      // 注入键（UU 远程）扫描码可能为 0 或不可信：以虚拟键查当前布局再兜底。
      SHORT scanned = ::VkKeyScanExW(static_cast<SHORT>(vk), layout);
      if (scanned != -1) {
        wchar_t c = static_cast<wchar_t>(scanned & 0xFF);
        if (c >= 0x20 && c != 0x7F) {
          out = c;
          return true;
        }
      }
      return false;
    };
    wchar_t cur_ch = 0;
    if (!translate(current_layout, cur_ch)) return std::nullopt;
    wchar_t startup_ch = cur_ch;
    bool have_startup = startup_keyboard_layout_ != nullptr &&
                        translate(startup_keyboard_layout_, startup_ch);
    bool drift = (startup_keyboard_layout_ != nullptr &&
                   current_layout != startup_keyboard_layout_) ||
                  (have_startup && startup_ch != cur_ch);
    // 输入法转换模式（中文组字）且布局未漂移：维持原样完全不接管。
    if (ime_converts && !drift) return std::nullopt;
    ULONGLONG now = ::GetTickCount64();
    while (!keyboard_layout_pending_.empty() &&
           now - keyboard_layout_pending_.front().tick_ms > 1000) {
      keyboard_layout_pending_.pop_front();
    }
    if (keyboard_layout_pending_.size() >= 16) keyboard_layout_pending_.pop_front();
    PendingKeyboardChar item;
    item.vk = vk;
    item.tick_ms = now;
    item.ch = cur_ch;
    item.drift = drift;
    item.ime_converts = ime_converts;
    keyboard_layout_pending_.push_back(item);
    if (drift) {
      if (!keyboard_drift_logged_) {
        keyboard_drift_logged_ = true;
        NativeLog("INFO", "keyboard layout drift takeover engaged");
      }
      // 输入法转换模式下不吞键：先让输入法组字；最终未形成组字（英文直通）时在 WM_CHAR 校正。
      if (ime_converts) return std::nullopt;
      return static_cast<LRESULT>(TRUE);
    }
    keyboard_drift_logged_ = false;
    return std::nullopt;
  }

  if (message == WM_CHAR) {
    if (packet_pending_) {
      // Detach worked: the character reached us untouched. Restoring the
      // IME context now is safe (IME interception for this message has
      // already passed) and the engine inserts the char itself.
      clear_packet_state();
      return std::nullopt;
    }
    if (!keyboard_layout_pending_.empty()) {
      PendingKeyboardChar pending = keyboard_layout_pending_.front();
      keyboard_layout_pending_.pop_front();
      if (::GetTickCount64() - pending.tick_ms <= 1000) {
        wchar_t incoming = static_cast<wchar_t>(wparam);
        if (pending.drift && pending.ime_converts) {
          // 漂移且输入法转换模式：已形成组字（中文拼音）则不校正；未组字（英文直通）才纠正布局漂移错位。
          HWND ime_hwnd2 = hwnd != nullptr ? hwnd
                          : (child_view_hwnd_ != nullptr ? child_view_hwnd_ : GetHandle());
          bool composing_now = false;
          if (HIMC himc = ::ImmGetContext(ime_hwnd2)) {
            composing_now = ::ImmGetCompositionStringW(himc, GCS_COMPSTR, nullptr, 0) > 0;
            ::ImmReleaseContext(ime_hwnd2, himc);
          }
          if (composing_now) return std::nullopt;
        }
        if (pending.drift || incoming != pending.ch) {
          static int remote_fix_logged = 0;
          if (remote_fix_logged < 20) {
            remote_fix_logged++;
            NativeLog("INFO", "remote keyboard char corrected vk=" + std::to_string(pending.vk) +
                                  " incoming=" + std::to_string(static_cast<int>(incoming)) +
                                  " forwarded=" + std::to_string(static_cast<int>(pending.ch)) +
                                  (pending.drift ? " drift=1" : " drift=0") +
                                  (pending.ime_converts ? " ime=1" : " ime=0"));
          }
          send_remote_text(std::wstring(1, pending.ch));
          return static_cast<LRESULT>(TRUE);
        }
      }
    }
    return std::nullopt;
  }
  return std::nullopt;
}

LRESULT CALLBACK FlutterWindow::ChildViewSubclassProc(
    HWND hwnd, UINT message, WPARAM wparam, LPARAM lparam,
    UINT_PTR subclass_id, DWORD_PTR ref_data) {
  auto* self = reinterpret_cast<FlutterWindow*>(ref_data);
  if (message == WM_NCHITTEST && self != nullptr) {
    HWND parent = ::GetParent(hwnd);
    if (parent != nullptr) {
      POINT pt = {static_cast<LONG>(static_cast<short>(LOWORD(lparam))),
                  static_cast<LONG>(static_cast<short>(HIWORD(lparam)))};
      // FLUTTERVIEW covers 100% of the frameless client rect; pass outer edge/corner
      // hit-tests back to Win32Window so Windows renders resize cursors and allows
      // 8-direction border dragging.
      if (self->HitTestResizeBorder(parent, pt) != HTNOWHERE) {
        return HTTRANSPARENT;
      }
    }
  }
  if (message == WM_GETOBJECT && self != nullptr && !self->allow_a11y_) {
    BOOL screen_reader = FALSE;
    ::SystemParametersInfoW(SPI_GETSCREENREADER, 0, &screen_reader, 0);
    if (!screen_reader) {
      // Flutter 3.50.1 FlutterPlatformNodeDelegateWindows::HitTestSync dereferences an
      // empty child weak_ptr (0x102da) during rapid overlay/semantics updates when Windows
      // UIA/MSAA background queries fire on click; suppress WM_GETOBJECT unless a screen
      // reader or --enable-a11y is active.
      if (!self->logged_a11y_guard_) {
        self->logged_a11y_guard_ = true;
        NativeLog("INFO", "WM_GETOBJECT guarded on FLUTTERVIEW (no active screen reader)");
      }
      return 0;
    }
  }
  if (message == WM_SETFOCUS && self != nullptr && !self->destroying_ &&
      self->window_channel_) {
    HWND parent = ::GetParent(hwnd);
    HWND fg = ::GetForegroundWindow();
    if (fg == hwnd || (parent != nullptr && fg == parent)) {
      self->window_channel_->InvokeMethod(
          "windowFocus", std::make_unique<flutter::EncodableValue>(true));
    }
  }
  if (message == WM_CAPTURECHANGED && self != nullptr && self->cross_drag_active_) {
    HWND new_cap = reinterpret_cast<HWND>(lparam);
    if (new_cap != hwnd) {
      self->CancelCrossWindowDragOnCaptureLost();
    }
  }
  if (message == WM_NCDESTROY) {
    ::RemoveWindowSubclass(hwnd, ChildViewSubclassProc, subclass_id);
    if (self != nullptr && self->child_view_hwnd_ == hwnd) {
      self->child_view_hwnd_ = nullptr;
    }
  }
  if (self != nullptr) {
    if (auto taken = self->HandleKeyboardLayoutTakeover(hwnd, message, wparam, lparam)) {
      return *taken;
    }
  }
  return ::DefSubclassProc(hwnd, message, wparam, lparam);
}

bool FlutterWindow::OnCreate() {
  if (!Win32Window::OnCreate()) {
    NativeLog("ERROR", "Win32Window::OnCreate failed");
    return false;
  }

  RECT frame = GetClientArea();
  flutter_controller_ = std::make_unique<flutter::FlutterViewController>(
      frame.right - frame.left, frame.bottom - frame.top, project_);
  if (!flutter_controller_->engine() || !flutter_controller_->view()) {
    NativeLog("ERROR", "FlutterViewController engine/view init failed");
    return false;
  }
  RegisterPlugins(flutter_controller_->engine());
  SetupWindowChannel();
  startup_keyboard_layout_ = ::GetKeyboardLayout(0);

  child_view_hwnd_ = flutter_controller_->view()->GetNativeWindow();
  SetChildContent(child_view_hwnd_);
  if (child_view_hwnd_ != nullptr) {
    if (!::SetWindowSubclass(child_view_hwnd_, ChildViewSubclassProc,
                             kChildViewSubclassId,
                             reinterpret_cast<DWORD_PTR>(this))) {
      NativeLog("WARN", "SetWindowSubclass on FLUTTERVIEW failed");
    }
  }

  wm_taskbar_created_ = ::RegisterWindowMessageW(L"TaskbarCreated");
  wm_activate_instance_ = ::RegisterWindowMessageW(BuildInstanceMsgName(L"ZiAgentDesktopActivate").c_str());
  wm_quit_all_ = ::RegisterWindowMessageW(BuildInstanceMsgName(L"ZiAgentDesktopQuitAll").c_str());
  wm_cross_tab_ping_ = ::RegisterWindowMessageW(BuildInstanceMsgName(L"ZiAgentCrossTabPing").c_str());
  if (!is_secondary_window_) {
    tray_icon_ = static_cast<HICON>(::LoadImageW(
        ::GetModuleHandleW(nullptr), MAKEINTRESOURCEW(IDI_APP_ICON), IMAGE_ICON,
        ::GetSystemMetrics(SM_CXSMICON), ::GetSystemMetrics(SM_CYSMICON),
        LR_SHARED));
    if (tray_icon_ == nullptr) {
      tray_icon_ = ::LoadIconW(::GetModuleHandleW(nullptr), MAKEINTRESOURCEW(IDI_APP_ICON));
    }
    AddTrayIcon();
  }

  flutter_controller_->engine()->SetNextFrameCallback([this]() {
    NativeLog("INFO", "first frame rendered, showing window");
    this->Show();
    last_visible_ = true;
    if (!destroying_ && window_channel_) {
      window_channel_->InvokeMethod(
          "windowVisibility", std::make_unique<flutter::EncodableValue>(true));
      HWND fg = ::GetForegroundWindow();
      HWND hwnd = GetHandle();
      bool focused = (fg == hwnd || (child_view_hwnd_ != nullptr && fg == child_view_hwnd_));
      window_channel_->InvokeMethod(
          "windowFocus", std::make_unique<flutter::EncodableValue>(focused));
      NotifyDesktopRect(true);
    }
    // One-shot cold startup page trim after initial paint settles.
    ::SetTimer(GetHandle(), kTrimTimerId, 2500, nullptr);
  });
  flutter_controller_->ForceRedraw();
  NativeLog("INFO", "FlutterWindow::OnCreate complete");
  return true;
}

void FlutterWindow::AddTrayIcon(bool show_balloon, const wchar_t* title,
                                const wchar_t* body) {
  HWND hwnd = GetHandle();
  if (hwnd == nullptr || tray_icon_ == nullptr) return;
  NOTIFYICONDATAW nid{};
  nid.cbSize = sizeof(nid);
  nid.hWnd = hwnd;
  nid.uID = kTrayIconId;
  nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
  nid.uCallbackMessage = kTrayCallbackMsg;
  nid.hIcon = tray_icon_;
  wcsncpy_s(nid.szTip, L"ZiAgent", _TRUNCATE);
  if (show_balloon && title && body) {
    nid.uFlags |= NIF_INFO;
    nid.dwInfoFlags = NIIF_INFO | NIIF_NOSOUND;
    wcsncpy_s(nid.szInfoTitle, title, _TRUNCATE);
    wcsncpy_s(nid.szInfo, body, _TRUNCATE);
  }
  DWORD op = tray_added_ ? NIM_MODIFY : NIM_ADD;
  if (::Shell_NotifyIconW(op, &nid)) {
    tray_added_ = true;
  } else if (!tray_added_ && ::Shell_NotifyIconW(NIM_ADD, &nid)) {
    tray_added_ = true;
  }
}

void FlutterWindow::RemoveTrayIcon() {
  if (!tray_added_) return;
  NOTIFYICONDATAW nid{};
  nid.cbSize = sizeof(nid);
  nid.hWnd = GetHandle();
  nid.uID = kTrayIconId;
  ::Shell_NotifyIconW(NIM_DELETE, &nid);
  tray_added_ = false;
}

void FlutterWindow::NotifyVisibilityChanged(bool visible) {
  if (last_visible_ == visible) return;
  last_visible_ = visible;
  if (destroying_ || !window_channel_) return;
  window_channel_->InvokeMethod(
      "windowVisibility", std::make_unique<flutter::EncodableValue>(visible));
}

void FlutterWindow::RestoreFromTray() {
  HWND hwnd = GetHandle();
  if (hwnd == nullptr) return;
  if (!::IsWindowVisible(hwnd)) {
    ::ShowWindow(hwnd, SW_SHOW);
  }
  if (::IsIconic(hwnd)) {
    ::ShowWindow(hwnd, SW_RESTORE);
  }
  ::SetForegroundWindow(hwnd);
  ::SetFocus(child_view_hwnd_ ? child_view_hwnd_ : hwnd);
  NotifyVisibilityChanged(true);
  NotifyWindowState();
  if (!destroying_ && window_channel_) {
    window_channel_->InvokeMethod(
        "windowFocus", std::make_unique<flutter::EncodableValue>(true));
  }
  if (flutter_controller_) {
    flutter_controller_->ForceRedraw();
  }
}

void FlutterWindow::HideToTray() {
  HWND hwnd = GetHandle();
  if (hwnd == nullptr) return;
  if (is_secondary_window_) {
    force_exit_ = true;
    ::DestroyWindow(hwnd);
    return;
  }
  CaptureNormalBounds(hwnd);
  SaveWindowBounds();
  ::ShowWindow(hwnd, SW_HIDE);
  NotifyVisibilityChanged(false);
  TrimProcessMemory();
  if (!shown_tray_balloon_) {
    shown_tray_balloon_ = true;
    AddTrayIcon(true, L"ZiAgent",
                L"\u5DF2\u6700\u5C0F\u5316\u5230\u7CFB\u7EDF\u6258\u76D8\uFF0C\u70B9\u51FB\u56FE\u6807\u6062\u590D\u7A97\u53E3\u6216\u53F3\u952E\u5F7B\u5E95\u9000\u51FA\u3002");
  }
}

void FlutterWindow::BeginQuitAll() {
  if (closing_all_) return;
  closing_all_ = true;
  if (wm_quit_all_ != 0) {
    DWORD self_pid = ::GetCurrentProcessId();
    EnumOtherZiAgentWindows([this, self_pid](HWND other) {
      ::PostMessageW(other, wm_quit_all_, self_pid, 0);
    });
  }
  HWND hwnd = GetHandle();
  if (window_channel_ && !destroying_ && hwnd != nullptr) {
    ::SetTimer(hwnd, kExitTimerId, 2000, nullptr);
    window_channel_->InvokeMethod(
        "trayAction", std::make_unique<flutter::EncodableValue>("quitAll"));
  } else {
    ExecuteForceExit(tracked_daemon_pid_);
  }
}

void FlutterWindow::ExecuteForceExit(DWORD daemon_pid) {
  HWND hwnd = GetHandle();
  if (hwnd != nullptr) {
    ::KillTimer(hwnd, kExitTimerId);
  }
  if (!is_secondary_window_ && (closing_all_ || !HasOtherZiAgentWindow())) {
    if (wm_quit_all_ != 0) {
      DWORD self_pid = ::GetCurrentProcessId();
      EnumOtherZiAgentWindows([this, self_pid](HWND other) {
        ::PostMessageW(other, wm_quit_all_, self_pid, 0);
      });
    }
    DWORD target_pid = daemon_pid > 0 ? daemon_pid : tracked_daemon_pid_;
    TerminateManagedDaemon(target_pid);
  }
  RemoveTrayIcon();
  force_exit_ = true;
  if (hwnd != nullptr && ::IsWindow(hwnd)) {
    ::DestroyWindow(hwnd);
  } else {
    ::PostQuitMessage(0);
  }
}

bool FlutterWindow::IsSameZiAgentWindow(HWND candidate) {
  if (candidate == nullptr || candidate == GetHandle() || candidate == cross_pill_hwnd_) return false;
  if (!::IsWindow(candidate) || !::IsWindowVisible(candidate) || ::IsIconic(candidate)) return false;
  auto it = cross_drag_verified_hwnds_.find(candidate);
  if (it != cross_drag_verified_hwnds_.end()) return it->second;

  bool verified = false;
  wchar_t cls[64] = {};
  if (::GetClassNameW(candidate, cls, 64) > 0 &&
      wcscmp(cls, L"FLUTTER_RUNNER_WIN32_WINDOW") == 0) {
    DWORD pid = 0;
    ::GetWindowThreadProcessId(candidate, &pid);
    std::wstring exe_dir = CurrentExeDirLower();
    if (ProcessImageNameMatches(pid, L"ziagent_desktop.exe", &exe_dir) && wm_cross_tab_ping_ != 0) {
      DWORD_PTR res = 0;
      if (::SendMessageTimeoutW(candidate, wm_cross_tab_ping_, 0, 0,
                                SMTO_ABORTIFHUNG, 60, &res) != 0 &&
          res == kCrossTabPingMagic) {
        verified = true;
      }
    }
  }
  cross_drag_verified_hwnds_[candidate] = verified;
  return verified;
}

void FlutterWindow::RenderAndShowCrossDragPill(POINT cursor_pt, bool has_target, UINT dpi) {
  EnsureGdiplusStarted();
  RegisterCrossPillClass();
  double scale = dpi > 0 ? static_cast<double>(dpi) / 96.0 : 1.0;
  int x = cursor_pt.x + static_cast<int>(std::lround(14.0 * scale));
  int y = cursor_pt.y + static_cast<int>(std::lround(14.0 * scale));

  if (cross_pill_hwnd_ == nullptr) {
    cross_pill_hwnd_ = ::CreateWindowExW(
        WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST,
        kCrossPillClassName, L"", WS_POPUP, x, y, 260, 44, nullptr, nullptr,
        ::GetModuleHandleW(nullptr), nullptr);
    cross_pill_dpi_ = 0;
  }
  if (cross_pill_hwnd_ == nullptr) return;

  bool needs_redraw = (cross_pill_dpi_ != dpi) || (cross_pill_has_target_ != has_target);
  if (!needs_redraw) {
    ::SetWindowPos(cross_pill_hwnd_, HWND_TOPMOST, x, y, 0, 0,
                   SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
    return;
  }

  cross_pill_dpi_ = dpi;
  cross_pill_has_target_ = has_target;

  std::wstring badge_text = has_target
      ? (cross_drag_en_ ? L"Move to window" : L"\u79FB\u5165\u6B64\u7A97\u53E3")
      : (cross_drag_en_ ? L"New window" : L"\u677E\u624B\u65B0\u5F00\u7A97\u53E3");
  std::wstring title_text = cross_drag_title_.empty()
      ? (cross_drag_en_ ? L"Session" : L"\u4F1A\u8BDD\u6807\u7B7E")
      : cross_drag_title_;
  if (title_text.size() > 24) {
    title_text = title_text.substr(0, 23) + L"\u2026";
  }

  float sf = static_cast<float>(scale);
  int w = static_cast<int>(std::lround(268.0f * sf));
  int h = static_cast<int>(std::lround(42.0f * sf));

  HDC screen_dc = ::GetDC(nullptr);
  HDC mem_dc = ::CreateCompatibleDC(screen_dc);
  BITMAPINFO bmi{};
  bmi.bmiHeader.biSize = sizeof(BITMAPINFOHEADER);
  bmi.bmiHeader.biWidth = w;
  bmi.bmiHeader.biHeight = -h;
  bmi.bmiHeader.biPlanes = 1;
  bmi.bmiHeader.biBitCount = 32;
  bmi.bmiHeader.biCompression = BI_RGB;
  void* bits = nullptr;
  HBITMAP dib = ::CreateDIBSection(screen_dc, &bmi, DIB_RGB_COLORS, &bits, nullptr, 0);
  if (dib != nullptr) {
    HGDIOBJ old_bmp = ::SelectObject(mem_dc, dib);
    {
      Gdiplus::Graphics g(mem_dc);
      g.SetSmoothingMode(Gdiplus::SmoothingModeAntiAlias);
      g.SetTextRenderingHint(Gdiplus::TextRenderingHintAntiAliasGridFit);
      g.Clear(Gdiplus::Color(0, 0, 0, 0));

      float pad = 2.0f * sf;
      float bw = static_cast<float>(w) - pad * 2.0f;
      float bh = static_cast<float>(h) - pad * 2.0f;
      Gdiplus::GraphicsPath bg_path;
      AddRoundedRectPath(bg_path, pad, pad, bw, bh, 11.0f * sf);

      Gdiplus::Color fill_col = cross_drag_dark_
          ? Gdiplus::Color(238, 30, 32, 38)
          : Gdiplus::Color(244, 251, 250, 248);
      Gdiplus::SolidBrush bg_brush(fill_col);
      g.FillPath(&bg_brush, &bg_path);

      Gdiplus::Color border_col = has_target
          ? Gdiplus::Color(235, 234, 88, 12)
          : (cross_drag_dark_ ? Gdiplus::Color(115, 255, 255, 255) : Gdiplus::Color(95, 100, 116, 139));
      Gdiplus::Pen border_pen(border_col, 1.4f * sf);
      g.DrawPath(&border_pen, &bg_path);

      Gdiplus::FontFamily ff(L"Microsoft YaHei UI");
      Gdiplus::Font title_font(&ff, 11.5f * sf, Gdiplus::FontStyleBold, Gdiplus::UnitPixel);
      Gdiplus::Font badge_font(&ff, 10.0f * sf, Gdiplus::FontStyleBold, Gdiplus::UnitPixel);

      Gdiplus::RectF badge_measure;
      g.MeasureString(badge_text.c_str(), -1, &badge_font, Gdiplus::PointF(0, 0), &badge_measure);
      float pill_w = badge_measure.Width + 14.0f * sf;
      float pill_h = 21.0f * sf;
      float pill_x = pad + bw - pill_w - 8.0f * sf;
      float pill_y = pad + (bh - pill_h) * 0.5f;

      Gdiplus::GraphicsPath badge_path;
      AddRoundedRectPath(badge_path, pill_x, pill_y, pill_w, pill_h, 7.0f * sf);
      Gdiplus::Color badge_bg = has_target
          ? (cross_drag_dark_ ? Gdiplus::Color(70, 249, 115, 22) : Gdiplus::Color(38, 234, 88, 12))
          : (cross_drag_dark_ ? Gdiplus::Color(32, 255, 255, 255) : Gdiplus::Color(22, 15, 23, 42));
      Gdiplus::SolidBrush badge_brush(badge_bg);
      g.FillPath(&badge_brush, &badge_path);

      Gdiplus::Color badge_fg = has_target
          ? (cross_drag_dark_ ? Gdiplus::Color(255, 253, 186, 116) : Gdiplus::Color(255, 194, 65, 12))
          : (cross_drag_dark_ ? Gdiplus::Color(225, 203, 213, 225) : Gdiplus::Color(225, 71, 85, 105));
      Gdiplus::SolidBrush badge_txt_brush(badge_fg);
      Gdiplus::StringFormat sf_center;
      sf_center.SetAlignment(Gdiplus::StringAlignmentCenter);
      sf_center.SetLineAlignment(Gdiplus::StringAlignmentCenter);
      g.DrawString(badge_text.c_str(), -1, &badge_font,
                   Gdiplus::RectF(pill_x, pill_y, pill_w, pill_h), &sf_center, &badge_txt_brush);

      Gdiplus::Color title_col = cross_drag_dark_
          ? Gdiplus::Color(248, 244, 244, 245)
          : Gdiplus::Color(248, 24, 24, 27);
      Gdiplus::SolidBrush title_brush(title_col);
      Gdiplus::StringFormat sf_title;
      sf_title.SetAlignment(Gdiplus::StringAlignmentNear);
      sf_title.SetLineAlignment(Gdiplus::StringAlignmentCenter);
      sf_title.SetTrimming(Gdiplus::StringTrimmingEllipsisCharacter);
      sf_title.SetFormatFlags(Gdiplus::StringFormatFlagsNoWrap);
      float tx = pad + 11.0f * sf;
      float tw = std::max(36.0f, pill_x - tx - 6.0f * sf);
      g.DrawString(title_text.c_str(), -1, &title_font,
                   Gdiplus::RectF(tx, pad, tw, bh), &sf_title, &title_brush);
    }
    POINT win_pos{x, y};
    SIZE win_size{w, h};
    POINT src_pt{0, 0};
    BLENDFUNCTION bf{AC_SRC_OVER, 0, 255, AC_SRC_ALPHA};
    ::UpdateLayeredWindow(cross_pill_hwnd_, screen_dc, &win_pos, &win_size, mem_dc, &src_pt, 0, &bf, ULW_ALPHA);
    ::ShowWindow(cross_pill_hwnd_, SW_SHOWNOACTIVATE);
    ::SelectObject(mem_dc, old_bmp);
    ::DeleteObject(dib);
  }
  ::DeleteDC(mem_dc);
  ::ReleaseDC(nullptr, screen_dc);
}

void FlutterWindow::HideCrossDragPill() {
  if (cross_pill_hwnd_ != nullptr && ::IsWindow(cross_pill_hwnd_)) {
    ::ShowWindow(cross_pill_hwnd_, SW_HIDE);
  }
}

void FlutterWindow::DestroyCrossDragPill() {
  if (cross_pill_hwnd_ != nullptr) {
    if (::IsWindow(cross_pill_hwnd_)) ::DestroyWindow(cross_pill_hwnd_);
    cross_pill_hwnd_ = nullptr;
  }
  cross_pill_dpi_ = 0;
  cross_pill_has_target_ = false;
}

void FlutterWindow::CancelCrossWindowDragOnCaptureLost() {
  if (!cross_drag_active_) return;
  cross_drag_active_ = false;
  cross_drag_was_outside_ = false;
  HWND old_target = cross_drag_target_hwnd_;
  cross_drag_target_hwnd_ = nullptr;
  cross_drag_verified_hwnds_.clear();
  DestroyCrossDragPill();
  if (old_target != nullptr) {
    SendCrossTabLeavePacket(GetHandle(), old_target);
  }
  if (!destroying_ && window_channel_) {
    window_channel_->InvokeMethod("crossTabCaptureLost", nullptr);
  }
}

void FlutterWindow::ShowTrayMenu() {
  HWND hwnd = GetHandle();
  if (hwnd == nullptr) return;
  HMENU menu = ::CreatePopupMenu();
  if (menu == nullptr) return;

  bool visible = ::IsWindowVisible(hwnd) != FALSE && !::IsIconic(hwnd);
  ::AppendMenuW(menu, MF_STRING, kCmdTrayToggleWindow,
                visible ? L"\u9690\u85CF\u7A97\u53E3\u5230\u7CFB\u7EDF\u6258\u76D8"
                        : L"\u663E\u793A ZiAgent \u4E3B\u7A97\u53E3");
  ::SetMenuDefaultItem(menu, kCmdTrayToggleWindow, FALSE);
  ::AppendMenuW(menu, MF_STRING, kCmdTrayNewSession, L"\u65B0\u5EFA\u5BF9\u8BDD");
  ::AppendMenuW(menu, MF_STRING, kCmdTrayNewWindow, L"\u65B0\u5EFA\u7A97\u53E3");
  ::AppendMenuW(menu, MF_STRING, kCmdTraySettings, L"\u6253\u5F00\u8BBE\u7F6E...");
  ::AppendMenuW(menu, MF_SEPARATOR, 0, nullptr);
  ::AppendMenuW(menu, MF_STRING, kCmdTrayOpenLogs, L"\u6253\u5F00\u65E5\u5FD7\u76EE\u5F55");
  ::AppendMenuW(menu, MF_STRING, kCmdTrayRestartDaemon,
                L"\u91CD\u542F\u540E\u7AEF\u5B88\u62A4\u8FDB\u7A0B");
  ::AppendMenuW(menu, MF_SEPARATOR, 0, nullptr);
  ::AppendMenuW(menu, MF_STRING, kCmdTrayExitAll,
                L"\u9000\u51FA ZiAgent\uFF08\u5173\u95ED\u524D\u540E\u7AEF\uFF09");

  POINT pt{};
  ::GetCursorPos(&pt);
  ::SetForegroundWindow(hwnd);
  UINT cmd = static_cast<UINT>(::TrackPopupMenuEx(
      menu, TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY, pt.x, pt.y, hwnd,
      nullptr));
  ::PostMessageW(hwnd, WM_NULL, 0, 0);
  ::DestroyMenu(menu);

  switch (cmd) {
    case kCmdTrayToggleWindow:
      if (visible) {
        HideToTray();
      } else {
        RestoreFromTray();
      }
      break;
    case kCmdTrayNewSession:
      RestoreFromTray();
      if (window_channel_ && !destroying_) {
        window_channel_->InvokeMethod(
            "trayAction",
            std::make_unique<flutter::EncodableValue>("newSession"));
      }
      break;
    case kCmdTrayNewWindow:
      SpawnSecondaryWindowProcess({"--new-window", "--fresh"});
      break;
    case kCmdTraySettings:
      RestoreFromTray();
      if (window_channel_ && !destroying_) {
        window_channel_->InvokeMethod(
            "trayAction",
            std::make_unique<flutter::EncodableValue>("openSettings"));
      }
      break;
    case kCmdTrayOpenLogs:
      OpenLogsFolder(hwnd);
      break;
    case kCmdTrayRestartDaemon:
      RestoreFromTray();
      if (window_channel_ && !destroying_) {
        window_channel_->InvokeMethod(
            "trayAction",
            std::make_unique<flutter::EncodableValue>("restartDaemon"));
      }
      break;
    case kCmdTrayExitAll:
      BeginQuitAll();
      break;
    default:
      break;
  }
}

void FlutterWindow::SetupWindowChannel() {
  window_channel_ = std::make_unique<flutter::MethodChannel<flutter::EncodableValue>>(
      flutter_controller_->engine()->messenger(),
      "ziagent/window",
      &flutter::StandardMethodCodec::GetInstance());

  window_channel_->SetMethodCallHandler(
      [this](const flutter::MethodCall<flutter::EncodableValue>& call,
             std::unique_ptr<flutter::MethodResult<flutter::EncodableValue>> result) {
        HWND hwnd = GetHandle();
        const auto& method = call.method_name();
        if (method == "minimize") {
          ::ShowWindow(hwnd, SW_MINIMIZE);
          NotifyVisibilityChanged(false);
          ::SetProcessWorkingSetSize(::GetCurrentProcess(), static_cast<SIZE_T>(-1),
                                     static_cast<SIZE_T>(-1));
          result->Success(flutter::EncodableValue(true));
        } else if (method == "toggleMaximize") {
          if (::IsZoomed(hwnd) && !manual_maximized_) {
            ::ShowWindow(hwnd, SW_RESTORE);
          } else if (IsEffectiveMaximized(hwnd)) {
            ApplyManualMaximize(hwnd, false);
          } else {
            ApplyManualMaximize(hwnd, true);
          }
          NotifyVisibilityChanged(true);
          NotifyWindowState();
          result->Success(flutter::EncodableValue(IsEffectiveMaximized(hwnd)));
        } else if (method == "isMaximized") {
          result->Success(flutter::EncodableValue(IsEffectiveMaximized(hwnd)));
        } else if (method == "isVisible") {
          result->Success(flutter::EncodableValue(
              ::IsWindowVisible(hwnd) != 0 && ::IsIconic(hwnd) == 0));
        } else if (method == "isFocused") {
          HWND fg = ::GetForegroundWindow();
          result->Success(flutter::EncodableValue(
              fg == hwnd || (child_view_hwnd_ != nullptr && fg == child_view_hwnd_)));
        } else if (method == "isSecondaryWindow") {
          result->Success(flutter::EncodableValue(is_secondary_window_));
        } else if (method == "getDesktopBackdrop") {
          desktop_backdrop_active_ = true;
          NotifyDesktopRect(true);
          RequestDesktopBackdropRefresh(std::move(result));
        } else if (method == "setDesktopBackdropEnabled") {
          const auto* enabled = std::get_if<bool>(call.arguments());
          desktop_backdrop_active_ = (enabled != nullptr && *enabled);
          if (desktop_backdrop_active_) {
            NotifyDesktopRect(true);
          }
          result->Success();
        } else if (method == "spawnNewWindow") {
          std::vector<std::string> args;
          if (const auto* list = std::get_if<flutter::EncodableList>(call.arguments())) {
            for (const auto& item : *list) {
              if (const auto* s = std::get_if<std::string>(&item)) args.push_back(*s);
            }
          }
          bool ok = SpawnSecondaryWindowProcess(args);
          result->Success(flutter::EncodableValue(ok));
        } else if (method == "close") {
          if (is_secondary_window_) {
            force_exit_ = true;
            result->Success(flutter::EncodableValue(true));
            ::DestroyWindow(hwnd);
          } else {
            HideToTray();
            result->Success(flutter::EncodableValue(true));
          }
        } else if (method == "hideToTray") {
          HideToTray();
          result->Success(flutter::EncodableValue(true));
        } else if (method == "restoreFromTray") {
          RestoreFromTray();
          result->Success(flutter::EncodableValue(true));
        } else if (method == "trimMemory") {
          TrimProcessMemory();
          result->Success(flutter::EncodableValue(true));
        } else if (method == "processMemoryStats") {
          PROCESS_MEMORY_COUNTERS_EX mc{};
          mc.cb = sizeof(mc);
          if (::GetProcessMemoryInfo(::GetCurrentProcess(),
                                     reinterpret_cast<PROCESS_MEMORY_COUNTERS*>(&mc),
                                     sizeof(mc))) {
            auto stats = flutter::EncodableMap();
            // SDK 26100 PROCESS_MEMORY_COUNTERS_EX has no PrivateWorkingSetSize (EX2) nor PrivateBytes:
            // wspriv approximates with WorkingSetSize, priv uses PrivateUsage (memstat log semantics).
            stats[flutter::EncodableValue("wspriv")] =
                flutter::EncodableValue(static_cast<int64_t>(mc.WorkingSetSize));
            stats[flutter::EncodableValue("priv")] =
                flutter::EncodableValue(static_cast<int64_t>(mc.PrivateUsage));
            stats[flutter::EncodableValue("peak")] =
                flutter::EncodableValue(static_cast<int64_t>(mc.PeakWorkingSetSize));
            result->Success(flutter::EncodableValue(stats));
          } else {
            result->Success();
          }
        } else if (method == "trackDaemonPid") {
          if (const auto* p = std::get_if<int32_t>(call.arguments())) {
            tracked_daemon_pid_ = *p > 0 ? static_cast<DWORD>(*p) : 0;
          } else if (const auto* p64 = std::get_if<int64_t>(call.arguments())) {
            tracked_daemon_pid_ = *p64 > 0 ? static_cast<DWORD>(*p64) : 0;
          }
          result->Success(flutter::EncodableValue(true));
        } else if (method == "stopDaemon") {
          DWORD pid = 0;
          if (const auto* p = std::get_if<int32_t>(call.arguments())) {
            pid = *p > 0 ? static_cast<DWORD>(*p) : 0;
          } else if (const auto* p64 = std::get_if<int64_t>(call.arguments())) {
            pid = *p64 > 0 ? static_cast<DWORD>(*p64) : 0;
          }
          TerminateManagedDaemon(pid > 0 ? pid : tracked_daemon_pid_);
          if (pid == 0 || pid == tracked_daemon_pid_) tracked_daemon_pid_ = 0;
          result->Success(flutter::EncodableValue(true));
        } else if (method == "forceExit") {
          DWORD pid = 0;
          if (const auto* p = std::get_if<int32_t>(call.arguments())) {
            pid = *p > 0 ? static_cast<DWORD>(*p) : 0;
          } else if (const auto* p64 = std::get_if<int64_t>(call.arguments())) {
            pid = *p64 > 0 ? static_cast<DWORD>(*p64) : 0;
          }
          result->Success(flutter::EncodableValue(true));
          ExecuteForceExit(pid);
        } else if (method == "startDrag") {
          // Reply first and post asynchronously so the UI/platform thread does not enter a
          // synchronous modal Win32 drag loop inside the MethodChannel callback.
          result->Success(flutter::EncodableValue(true));
          if (manual_maximized_ && !::IsZoomed(hwnd)) {
            // Manually maximized windows have no WS_MAXIMIZE for DWM to
            // snap-restore on caption drag; restore to the normal rect first.
            ApplyManualMaximize(hwnd, false);
            NotifyWindowState();
          }
          POINT pt{};
          ::GetCursorPos(&pt);
          ::ReleaseCapture();
          ::PostMessage(hwnd, WM_NCLBUTTONDOWN, HTCAPTION, MAKELPARAM(pt.x, pt.y));
        } else if (method == "setTitle") {
          if (const auto* s = std::get_if<std::string>(call.arguments())) {
            std::wstring ws = Utf8ToWide(*s);
            if (!ws.empty()) ::SetWindowTextW(hwnd, ws.c_str());
          }
          result->Success(flutter::EncodableValue(true));
        } else if (method == "showNotification") {
          std::wstring title = L"ZiAgent";
          std::wstring body;
          if (const auto* args = std::get_if<flutter::EncodableMap>(call.arguments())) {
            if (auto it = args->find(flutter::EncodableValue("title")); it != args->end()) {
              if (const auto* s = std::get_if<std::string>(&it->second); s && !s->empty()) {
                title = Utf8ToWide(*s);
              }
            }
            if (auto it = args->find(flutter::EncodableValue("body")); it != args->end()) {
              if (const auto* s = std::get_if<std::string>(&it->second)) {
                body = Utf8ToWide(*s);
              }
            }
          }
          if (!is_secondary_window_ && !body.empty()) {
            AddTrayIcon(true, title.c_str(), body.c_str());
          }
          result->Success(flutter::EncodableValue(true));
        } else if (method == "setAutoStart") {
  const bool enabled = std::get<bool>(*call.arguments());
  const wchar_t* k_auto_start_key = L"Software\\Microsoft\\Windows\\CurrentVersion\\Run";
  HKEY hkey = nullptr;
  bool ok = false;
  if (RegCreateKeyExW(HKEY_CURRENT_USER, k_auto_start_key, 0, nullptr, 0, KEY_QUERY_VALUE | KEY_SET_VALUE, nullptr, &hkey, nullptr) == ERROR_SUCCESS) {
    if (enabled) {
      wchar_t exe_path[MAX_PATH] = {};
      const DWORD len = GetModuleFileNameW(nullptr, exe_path, MAX_PATH);
      if (len > 0 && len < MAX_PATH) {
        const std::wstring value = std::wstring(L"\"") + exe_path + L"\"";
        ok = RegSetValueExW(hkey, L"ZiAgent", 0, REG_SZ,
                            reinterpret_cast<const BYTE*>(value.c_str()),
                            static_cast<DWORD>((value.size() + 1) * sizeof(wchar_t))) == ERROR_SUCCESS;
      }
    } else {
      const bool existed = RegQueryValueExW(hkey, L"ZiAgent", nullptr, nullptr, nullptr, nullptr) == ERROR_SUCCESS;
      ok = !existed || RegDeleteValueW(hkey, L"ZiAgent") == ERROR_SUCCESS;
    }
    RegCloseKey(hkey);
  }
  result->Success(flutter::EncodableValue(ok));
} else if (method == "setPreventSleep") {
          bool enable = false;
          if (const auto* b = std::get_if<bool>(call.arguments())) {
            enable = *b;
          }
          ::SetThreadExecutionState(enable ? (ES_CONTINUOUS | ES_SYSTEM_REQUIRED)
                                           : ES_CONTINUOUS);
          result->Success(flutter::EncodableValue(true));
        } else if (method == "setDarkMode") {
          BOOL dark = FALSE;
          if (const auto* b = std::get_if<bool>(call.arguments())) {
            dark = *b ? TRUE : FALSE;
          }
          ::DwmSetWindowAttribute(hwnd, 20 /* DWMWA_USE_IMMERSIVE_DARK_MODE */, &dark,
                                  sizeof(dark));
          result->Success(flutter::EncodableValue(true));
        } else if (method == "readClipboardMedia") {
          result->Success(ReadWindowsClipboardMedia(hwnd));
        } else if (method == "revealInFolder") {
          bool ok = false;
          if (const auto* s = std::get_if<std::string>(call.arguments())) {
            ok = RevealInExplorer(hwnd, Utf8ToWide(*s));
          }
          result->Success(flutter::EncodableValue(ok));
        } else if (method == "getPdfInfo") {
          const auto* args = std::get_if<flutter::EncodableMap>(call.arguments());
          if (!args) {
            result->Error("bad_args", "getPdfInfo requires map");
            return;
          }
          std::string path;
          int64_t request_id = 0;
          if (auto it = args->find(flutter::EncodableValue("path")); it != args->end()) {
            if (const auto* s = std::get_if<std::string>(&it->second)) path = *s;
          }
          if (auto it = args->find(flutter::EncodableValue("requestId")); it != args->end()) {
            if (const auto* i64 = std::get_if<int64_t>(&it->second)) request_id = *i64;
            else if (const auto* i = std::get_if<int32_t>(&it->second)) request_id = *i;
          }
          // Deferred MethodResult replies never reach Dart in this runner
          // (measured: native finishes in ms, Dart times out); reply now and
          // push the payload via InvokeMethod correlated by requestId.
          result->Success(flutter::EncodableValue());
          GetPdfInfoAsyncNative(path, [hwnd, request_id](PdfInfoResult info) {
            auto* reply = new PendingPdfInfoReply{
                request_id,
                std::move(info),
            };
            if (!::PostMessageW(hwnd, kPdfInfoMsg, 0,
                                reinterpret_cast<LPARAM>(reply))) {
              delete reply;
            }
          });
        } else if (method == "closePdfCache") {
          if (const auto* s = std::get_if<std::string>(call.arguments())) {
            ClosePdfDocCacheNative(*s);
          }
          result->Success(flutter::EncodableValue(true));
        } else if (method == "beginCrossWindowDrag") {
          cross_drag_payload_json_.clear();
          cross_drag_title_.clear();
          cross_drag_dark_ = false;
          cross_drag_en_ = false;
          if (const auto* args = std::get_if<flutter::EncodableMap>(call.arguments())) {
            if (auto it = args->find(flutter::EncodableValue("payloadJson")); it != args->end()) {
              if (const auto* s = std::get_if<std::string>(&it->second)) cross_drag_payload_json_ = *s;
            }
            if (auto it = args->find(flutter::EncodableValue("title")); it != args->end()) {
              if (const auto* s = std::get_if<std::string>(&it->second)) cross_drag_title_ = Utf8ToWide(*s);
            }
            if (auto it = args->find(flutter::EncodableValue("dark")); it != args->end()) {
              if (const auto* b = std::get_if<bool>(&it->second)) cross_drag_dark_ = *b;
            }
            if (auto it = args->find(flutter::EncodableValue("en")); it != args->end()) {
              if (const auto* b = std::get_if<bool>(&it->second)) cross_drag_en_ = *b;
            }
          }
          cross_drag_active_ = true;
          cross_drag_was_outside_ = false;
          cross_drag_target_hwnd_ = nullptr;
          cross_drag_verified_hwnds_.clear();
          HWND cap_target = child_view_hwnd_ != nullptr ? child_view_hwnd_ : hwnd;
          if ((::GetKeyState(VK_LBUTTON) & 0x8000) != 0 && ::GetCapture() != cap_target) {
            ::SetCapture(cap_target);
          }
          result->Success(flutter::EncodableValue(true));
        } else if (method == "updateCrossWindowDrag") {
          flutter::EncodableMap out;
          bool outside = false;
          bool over_target = false;
          if (cross_drag_active_) {
            POINT pt{};
            ::GetCursorPos(&pt);
            HWND raw_hit = ::WindowFromPoint(pt);
            HWND root = raw_hit != nullptr ? ::GetAncestor(raw_hit, GA_ROOT) : nullptr;
            bool inside_self = (root == hwnd);
            if (inside_self) {
              HideCrossDragPill();
              if (cross_drag_target_hwnd_ != nullptr) {
                SendCrossTabLeavePacket(hwnd, cross_drag_target_hwnd_);
                cross_drag_target_hwnd_ = nullptr;
              }
            } else {
              outside = true;
              cross_drag_was_outside_ = true;
              HWND target = (root != nullptr && IsSameZiAgentWindow(root)) ? root : nullptr;
              over_target = (target != nullptr);
              if (cross_drag_target_hwnd_ != nullptr && cross_drag_target_hwnd_ != target) {
                SendCrossTabLeavePacket(hwnd, cross_drag_target_hwnd_);
              }
              cross_drag_target_hwnd_ = target;
              HMONITOR mon = ::MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
              UINT dpi = FlutterDesktopGetDpiForMonitor(mon);
              RenderAndShowCrossDragPill(pt, over_target, dpi);
              if (target != nullptr) {
                SendCrossTabPacket(hwnd, target, kCopyDataCrossTabHover,
                                   pt.x, pt.y, "", cross_drag_payload_json_);
              }
            }
          }
          out[flutter::EncodableValue("outside")] = flutter::EncodableValue(outside);
          out[flutter::EncodableValue("overTarget")] = flutter::EncodableValue(over_target);
          result->Success(flutter::EncodableValue(out));
        } else if (method == "endCrossWindowDrag") {
          bool commit = false;
          std::string drag_id;
          if (const auto* args = std::get_if<flutter::EncodableMap>(call.arguments())) {
            if (auto it = args->find(flutter::EncodableValue("commit")); it != args->end()) {
              if (const auto* b = std::get_if<bool>(&it->second)) commit = *b;
            }
            if (auto it = args->find(flutter::EncodableValue("dragId")); it != args->end()) {
              if (const auto* s = std::get_if<std::string>(&it->second)) drag_id = *s;
            }
          }
          POINT pt{};
          ::GetCursorPos(&pt);
          HWND target = cross_drag_target_hwnd_;
          bool was_outside = cross_drag_was_outside_;
          cross_drag_active_ = false;
          cross_drag_was_outside_ = false;
          cross_drag_target_hwnd_ = nullptr;
          cross_drag_verified_hwnds_.clear();
          DestroyCrossDragPill();
          HWND cap = ::GetCapture();
          if (cap != nullptr && (cap == hwnd || cap == child_view_hwnd_)) {
            ::ReleaseCapture();
          }
          bool dropped_on_target = false;
          if (commit && target != nullptr && ::IsWindow(target)) {
            DWORD tpid = 0;
            ::GetWindowThreadProcessId(target, &tpid);
            if (tpid != 0) ::AllowSetForegroundWindow(tpid);
            dropped_on_target = SendCrossTabPacket(
                hwnd, target, kCopyDataCrossTabDrop,
                pt.x, pt.y, drag_id, cross_drag_payload_json_);
            if (dropped_on_target) {
              if (::IsIconic(target)) ::ShowWindow(target, SW_RESTORE);
              ::SetForegroundWindow(target);
            }
          } else if (target != nullptr && ::IsWindow(target)) {
            SendCrossTabLeavePacket(hwnd, target);
          }
          cross_drag_payload_json_.clear();
          cross_drag_title_.clear();
          flutter::EncodableMap out;
          out[flutter::EncodableValue("droppedOnTarget")] = flutter::EncodableValue(dropped_on_target);
          out[flutter::EncodableValue("outside")] = flutter::EncodableValue(was_outside);
          result->Success(flutter::EncodableValue(out));
        } else if (method == "ackCrossWindowDrop") {
          int64_t target_raw = 0;
          std::string drag_id;
          bool accepted = false;
          if (const auto* args = std::get_if<flutter::EncodableMap>(call.arguments())) {
            if (auto it = args->find(flutter::EncodableValue("targetHwnd")); it != args->end()) {
              if (const auto* i64 = std::get_if<int64_t>(&it->second)) target_raw = *i64;
              else if (const auto* i32 = std::get_if<int32_t>(&it->second)) target_raw = *i32;
            }
            if (auto it = args->find(flutter::EncodableValue("dragId")); it != args->end()) {
              if (const auto* s = std::get_if<std::string>(&it->second)) drag_id = *s;
            }
            if (auto it = args->find(flutter::EncodableValue("ok")); it != args->end()) {
              if (const auto* b = std::get_if<bool>(&it->second)) accepted = *b;
            }
          }
          HWND target = reinterpret_cast<HWND>(static_cast<uintptr_t>(target_raw));
          bool sent = SendCrossTabAckPacket(hwnd, target, drag_id, accepted);
          result->Success(flutter::EncodableValue(sent));
        } else if (method == "renderPdfPage") {
          const auto* args = std::get_if<flutter::EncodableMap>(call.arguments());
          if (!args) {
            result->Error("bad_args", "renderPdfPage requires map");
            return;
          }
          std::string path;
          int page = 0;
          uint32_t width = 1200;
          if (auto it = args->find(flutter::EncodableValue("path")); it != args->end()) {
            if (const auto* s = std::get_if<std::string>(&it->second)) path = *s;
          }
          if (auto it = args->find(flutter::EncodableValue("page")); it != args->end()) {
            if (const auto* i = std::get_if<int32_t>(&it->second)) page = *i;
            else if (const auto* i64 = std::get_if<int64_t>(&it->second)) page = static_cast<int>(*i64);
          }
          if (auto it = args->find(flutter::EncodableValue("width")); it != args->end()) {
            if (const auto* i = std::get_if<int32_t>(&it->second); i && *i > 0) width = static_cast<uint32_t>(*i);
            else if (const auto* i64 = std::get_if<int64_t>(&it->second); i64 && *i64 > 0) width = static_cast<uint32_t>(*i64);
          }
          int64_t request_id = 0;
          if (auto it = args->find(flutter::EncodableValue("requestId")); it != args->end()) {
            if (const auto* i64 = std::get_if<int64_t>(&it->second)) request_id = *i64;
            else if (const auto* i = std::get_if<int32_t>(&it->second)) request_id = *i;
          }
          result->Success(flutter::EncodableValue());
          RenderPdfPageAsyncNative(
              path, page, width, [hwnd, request_id](PdfRenderResult rendered) {
                auto* reply = new PendingPdfReply{
                    request_id,
                    std::move(rendered),
                };
                if (!::PostMessageW(hwnd, kPdfResultMsg, 0,
                                    reinterpret_cast<LPARAM>(reply))) {
                  delete reply;
                }
              });
        } else {
          result->NotImplemented();
        }
      });
}

void FlutterWindow::NotifyWindowState() {
  if (destroying_ || !window_channel_ || GetHandle() == nullptr) return;
  bool max_now = IsEffectiveMaximized(GetHandle());
  if (max_now != last_maximized_) {
    last_maximized_ = max_now;
    window_channel_->InvokeMethod(
        "windowState",
        std::make_unique<flutter::EncodableValue>(max_now));
  }
}

void FlutterWindow::NotifyDesktopRect(bool force) {
  if (!desktop_backdrop_active_) return;
  HWND hwnd = GetHandle();
  if (destroying_ || !window_channel_ || hwnd == nullptr || ::IsIconic(hwnd)) return;
  ULONGLONG now = ::GetTickCount64();
  if (!force && now - last_desktop_rect_tick_ < 16) return;
  double rect[4] = {};
  HMONITOR mon = nullptr;
  if (!ComputeNormalizedDesktopRect(hwnd, rect, &mon)) return;
  bool changed = force;
  for (int i = 0; i < 4 && !changed; ++i) {
    if (std::fabs(rect[i] - last_desktop_rect_[i]) > 0.0005) changed = true;
  }
  if (!changed && mon == last_backdrop_monitor_) return;
  last_desktop_rect_tick_ = now;
  for (int i = 0; i < 4; ++i) last_desktop_rect_[i] = rect[i];
  flutter::EncodableList list;
  list.reserve(4);
  for (int i = 0; i < 4; ++i) list.emplace_back(rect[i]);
  window_channel_->InvokeMethod(
      "windowDesktopRect",
      std::make_unique<flutter::EncodableValue>(std::move(list)));
  if (last_backdrop_monitor_ != nullptr && mon != nullptr &&
      mon != last_backdrop_monitor_) {
    last_backdrop_monitor_ = mon;
    RequestDesktopBackdropRefresh(nullptr);
  } else if (last_backdrop_monitor_ == nullptr && mon != nullptr) {
    last_backdrop_monitor_ = mon;
  }
}

void FlutterWindow::RequestDesktopBackdropRefresh(
    std::unique_ptr<flutter::MethodResult<flutter::EncodableValue>> pending_result) {
  HWND hwnd = GetHandle();
  if (destroying_ || hwnd == nullptr) {
    if (pending_result) pending_result->Success(flutter::EncodableValue(flutter::EncodableMap{}));
    return;
  }
  double rect[4] = {0.0, 0.0, 1.0, 1.0};
  HMONITOR mon = nullptr;
  ComputeNormalizedDesktopRect(hwnd, rect, &mon);
  if (mon != nullptr) last_backdrop_monitor_ = mon;
  std::wstring wp_path = ResolveMonitorWallpaperPath(hwnd);
  if (wp_path.empty()) {
    if (pending_result) pending_result->Success(flutter::EncodableValue(flutter::EncodableMap{}));
    return;
  }
  auto* raw_res = pending_result.release();
  CaptureDesktopBackdropAsyncNative(
      wp_path, [hwnd, raw_res, rect](DesktopBackdropResult backdrop) {
        auto* reply = new PendingBackdropReply{
            std::unique_ptr<flutter::MethodResult<flutter::EncodableValue>>(raw_res),
            std::move(backdrop),
            {rect[0], rect[1], rect[2], rect[3]},
        };
        if (!::PostMessageW(hwnd, kBackdropResultMsg, 0,
                            reinterpret_cast<LPARAM>(reply))) {
          delete reply;
        }
      });
}

void FlutterWindow::OnDestroy() {
  destroying_ = true;
  if (cross_drag_target_hwnd_ != nullptr) {
    SendCrossTabLeavePacket(GetHandle(), cross_drag_target_hwnd_);
    cross_drag_target_hwnd_ = nullptr;
  }
  cross_drag_active_ = false;
  DestroyCrossDragPill();
  ::SetThreadExecutionState(ES_CONTINUOUS);
  RemoveTrayIcon();
  if (flutter_controller_ || child_view_hwnd_ != nullptr) {
    NativeLog("INFO", "FlutterWindow::OnDestroy");
  }
  if (child_view_hwnd_ != nullptr) {
    ::RemoveWindowSubclass(child_view_hwnd_, ChildViewSubclassProc, kChildViewSubclassId);
    child_view_hwnd_ = nullptr;
  }
  window_channel_.reset();
  if (flutter_controller_) {
    flutter_controller_ = nullptr;
  }
  Win32Window::OnDestroy();
}

LRESULT FlutterWindow::MessageHandler(HWND hwnd, UINT const message,
                                      WPARAM const wparam,
                                      LPARAM const lparam) noexcept {
  if (wm_taskbar_created_ != 0 && message == wm_taskbar_created_) {
    if (!is_secondary_window_) {
      tray_added_ = false;
      AddTrayIcon();
    }
    return 0;
  }
  if (wm_activate_instance_ != 0 && message == wm_activate_instance_) {
    RestoreFromTray();
    return 0;
  }
  if (wm_quit_all_ != 0 && message == wm_quit_all_) {
    force_exit_ = true;
    RemoveTrayIcon();
    if (hwnd != nullptr && ::IsWindow(hwnd)) {
      ::DestroyWindow(hwnd);
    }
    return 0;
  }
  if (wm_cross_tab_ping_ != 0 && message == wm_cross_tab_ping_) {
    return static_cast<LRESULT>(kCrossTabPingMagic);
  }
  if (message == WM_COPYDATA) {
    const auto* cds = reinterpret_cast<const COPYDATASTRUCT*>(lparam);
    if (cds != nullptr &&
        (cds->dwData == kCopyDataCrossTabHover ||
         cds->dwData == kCopyDataCrossTabLeave ||
         cds->dwData == kCopyDataCrossTabDrop ||
         cds->dwData == kCopyDataCrossTabAck)) {
      if (destroying_ || !window_channel_) return 0;
      if (cds->dwData == kCopyDataCrossTabLeave) {
        window_channel_->InvokeMethod("crossTabLeave", nullptr);
        return 1;
      }
      if (cds->dwData == kCopyDataCrossTabAck &&
          cds->cbData >= sizeof(CrossTabAckPacket) && cds->lpData != nullptr) {
        const auto* pkt = reinterpret_cast<const CrossTabAckPacket*>(cds->lpData);
        size_t id_len = ::strnlen(pkt->drag_id, sizeof(pkt->drag_id));
        flutter::EncodableMap args;
        args[flutter::EncodableValue("dragId")] = flutter::EncodableValue(std::string(pkt->drag_id, id_len));
        args[flutter::EncodableValue("ok")] = flutter::EncodableValue(pkt->ok != 0);
        window_channel_->InvokeMethod(
            "crossTabAck", std::make_unique<flutter::EncodableValue>(std::move(args)));
        return 1;
      }
      if ((cds->dwData == kCopyDataCrossTabHover || cds->dwData == kCopyDataCrossTabDrop) &&
          cds->cbData >= sizeof(CrossTabPacketHeader) && cds->lpData != nullptr) {
        const auto* raw = static_cast<const uint8_t*>(cds->lpData);
        CrossTabPacketHeader hdr{};
        std::memcpy(&hdr, raw, sizeof(hdr));
        size_t expected = sizeof(hdr) + hdr.id_len + hdr.json_len;
        if (cds->cbData < expected) return 0;
        std::string drag_id(reinterpret_cast<const char*>(raw + sizeof(hdr)), hdr.id_len);
        std::string payload_json(reinterpret_cast<const char*>(raw + sizeof(hdr) + hdr.id_len), hdr.json_len);
        POINT pt{hdr.sx, hdr.sy};
        HWND ref = (child_view_hwnd_ != nullptr && ::IsWindow(child_view_hwnd_)) ? child_view_hwnd_ : hwnd;
        ::ScreenToClient(ref, &pt);
        UINT dpi = FlutterDesktopGetDpiForHWND(hwnd);
        double scale = dpi > 0 ? static_cast<double>(dpi) / 96.0 : 1.0;
        flutter::EncodableMap args;
        args[flutter::EncodableValue("x")] = flutter::EncodableValue(static_cast<double>(pt.x) / scale);
        args[flutter::EncodableValue("y")] = flutter::EncodableValue(static_cast<double>(pt.y) / scale);
        args[flutter::EncodableValue("payloadJson")] = flutter::EncodableValue(std::move(payload_json));
        if (cds->dwData == kCopyDataCrossTabHover) {
          window_channel_->InvokeMethod(
              "crossTabHover", std::make_unique<flutter::EncodableValue>(std::move(args)));
        } else {
          int64_t sender_hwnd = static_cast<int64_t>(reinterpret_cast<uintptr_t>(reinterpret_cast<HWND>(wparam)));
          args[flutter::EncodableValue("sourceHwnd")] = flutter::EncodableValue(sender_hwnd);
          args[flutter::EncodableValue("dragId")] = flutter::EncodableValue(std::move(drag_id));
          window_channel_->InvokeMethod(
              "crossTabDrop", std::make_unique<flutter::EncodableValue>(std::move(args)));
        }
        return 1;
      }
    }
  }
  if (message == kPdfInfoMsg) {
    auto* reply = reinterpret_cast<PendingPdfInfoReply*>(lparam);
    NativeLog("INFO", std::string("pdf-reply info msg received ok=") + (reply != nullptr && reply->info.ok ? "1" : "0") + " pages=" + std::to_string(reply != nullptr ? reply->info.pages.size() : 0));
    if (reply != nullptr) {
      if (!destroying_ && window_channel_) {
        // Do NOT InvokeMethod/Success from this WndProc: delivery to the Dart
        // isolate (same thread) deadlocks the platform thread (measured:
        // handler stuck, Dart times out). File signal below is the transport.
        {
          std::string json = "{\"ok\":";
          json += reply->info.ok ? "true" : "false";
          json += ",\"error\":\"" + PdfJsonEscape(reply->info.error) + "\"";
          json += ",\"pageCount\":" + std::to_string(reply->info.page_count);
          json += ",\"encrypted\":";
          json += reply->info.is_encrypted ? "true" : "false";
          json += ",\"pages\":[";
          for (size_t pi = 0; pi < reply->info.pages.size(); ++pi) {
            if (pi > 0) json += ",";
            json += "{\"w\":" + std::to_string(reply->info.pages[pi].width_pt) + ",\"h\":" + std::to_string(reply->info.pages[pi].height_pt) + "}";
          }
          json += "]}";
          const auto path = ZiPdfTempPath("ziagent_pdf_info_" + std::to_string(static_cast<long long>(::GetCurrentProcessId())) + "_" + std::to_string(reply->request_id) + ".json");
          const bool wok = WritePdfBinaryFile(path, reinterpret_cast<const uint8_t*>(json.data()), json.size());
          NativeLog("INFO", "pdf-file info written req=" + std::to_string(reply->request_id) + " ok=" + (wok ? "1" : "0"));
        }
      }
      delete reply;
    }
    return 0;
  }
  if (message == kPdfResultMsg) {
    auto* reply = reinterpret_cast<PendingPdfReply*>(lparam);
    NativeLog("INFO", std::string("pdf-reply render msg received ok=") + (reply != nullptr && reply->rendered.ok ? "1" : "0") + " png=" + std::to_string(reply != nullptr ? reply->rendered.png.size() : 0));
    if (reply != nullptr) {
      if (!destroying_ && window_channel_) {
        // No InvokeMethod here either (see pdfInfoResult above): file only.
        {
          const auto base = "ziagent_pdf_render_" + std::to_string(static_cast<long long>(::GetCurrentProcessId())) + "_" + std::to_string(reply->request_id);
          if (reply->rendered.ok && !reply->rendered.png.empty()) {
            WritePdfBinaryFile(ZiPdfTempPath(base + ".png"), reply->rendered.png.data(), reply->rendered.png.size());
          }
          std::string json = "{\"ok\":";
          json += reply->rendered.ok ? "true" : "false";
          json += ",\"error\":\"" + PdfJsonEscape(reply->rendered.error) + "\"";
          json += ",\"pageCount\":" + std::to_string(reply->rendered.page_count);
          json += ",\"page\":" + std::to_string(reply->rendered.page_index) + "}";
          const bool wok = WritePdfBinaryFile(ZiPdfTempPath(base + ".json"), reinterpret_cast<const uint8_t*>(json.data()), json.size());
          NativeLog("INFO", "pdf-file render written req=" + std::to_string(reply->request_id) + " ok=" + (wok ? "1" : "0"));
        }
      }
      delete reply;
    }
    return 0;
  }
  if (message == kBackdropResultMsg) {
    auto* reply = reinterpret_cast<PendingBackdropReply*>(lparam);
    if (reply != nullptr) {
      if (!destroying_) {
        flutter::EncodableMap out;
        if (reply->backdrop.ok && !reply->backdrop.png.empty()) {
          out[flutter::EncodableValue("png")] =
              flutter::EncodableValue(std::move(reply->backdrop.png));
          flutter::EncodableList rect_list;
          rect_list.reserve(4);
          for (int i = 0; i < 4; ++i) rect_list.emplace_back(reply->rect[i]);
          out[flutter::EncodableValue("rect")] =
              flutter::EncodableValue(std::move(rect_list));
        }
        if (reply->result) {
          reply->result->Success(flutter::EncodableValue(out));
        } else if (window_channel_ && !out.empty()) {
          window_channel_->InvokeMethod(
              "desktopBackdropUpdated",
              std::make_unique<flutter::EncodableValue>(std::move(out)));
        }
      }
      delete reply;
    }
    return 0;
  }
  if (message == kTrayCallbackMsg) {
    UINT evt = LOWORD(lparam);
    if (evt == WM_LBUTTONUP || evt == WM_LBUTTONDBLCLK) {
      RestoreFromTray();
    } else if (evt == WM_RBUTTONUP || evt == WM_CONTEXTMENU) {
      ShowTrayMenu();
    }
    return 0;
  }
  if (message == WM_CLOSE && !force_exit_ && is_secondary_window_) {
    // 独立窗点叉先通知 Dart 注销恢复登记并刷盘，再销毁（否则登记残留、重启复活已关窗口）。
    if (window_channel_ != nullptr) { window_channel_->InvokeMethod("secondaryCloseRequested", std::make_unique<flutter::EncodableValue>(true)); return 0; }
  }
  if (message == WM_CLOSE && !force_exit_ && !is_secondary_window_) {
    // 点叉直接退出（不再隐藏到托盘）：走统一退出流程，Dart 侧先同步落盘再退，另有 2 秒兜底强退。
    BeginQuitAll();
    return 0;
  }
  if (message == WM_QUERYENDSESSION) {
    return TRUE;
  }
  if (message == WM_ENDSESSION && wparam == TRUE) {
    if (!is_secondary_window_) {
      TerminateManagedDaemon(tracked_daemon_pid_);
    }
    RemoveTrayIcon();
    force_exit_ = true;
  }

  if (message == WM_NCHITTEST) {
    POINT pt = {static_cast<LONG>(static_cast<short>(LOWORD(lparam))),
                static_cast<LONG>(static_cast<short>(HIWORD(lparam)))};
    LRESULT hit = HitTestResizeBorder(hwnd, pt);
    if (hit != HTNOWHERE) {
      return hit;
    }
  }
  if (message == WM_SETCURSOR) {
    UINT hit = LOWORD(lparam);
    if (hit >= HTLEFT && hit <= HTBOTTOMRIGHT) {
      return ::DefWindowProc(hwnd, message, wparam, lparam);
    }
  }

  if (message == WM_ACTIVATE && !destroying_ && window_channel_) {
    bool focused = LOWORD(wparam) != WA_INACTIVE;
    if (focused && ::IsWindowVisible(hwnd) && !::IsIconic(hwnd)) {
      NotifyVisibilityChanged(true);
    }
    window_channel_->InvokeMethod(
        "windowFocus", std::make_unique<flutter::EncodableValue>(focused));
  }

  // Keyboard-layout drift takeover: shared helper (also wired into the
  // FLUTTERVIEW child subclass proc, where keyboard focus normally lives).
  if (auto taken = HandleKeyboardLayoutTakeover(hwnd, message, wparam, lparam)) {
    return *taken;
  }

  if (flutter_controller_) {
    std::optional<LRESULT> result =
        flutter_controller_->HandleTopLevelWindowProc(hwnd, message, wparam, lparam);
    if (result) {
      return *result;
    }
  }

  switch (message) {
    case WM_FONTCHANGE:
      if (flutter_controller_ && flutter_controller_->engine()) {
        flutter_controller_->engine()->ReloadSystemFonts();
      }
      break;
    case WM_TIMER:
      if (wparam == kTrimTimerId) {
        ::KillTimer(hwnd, kTrimTimerId);
        TrimProcessMemory();
        return 0;
      }
      if (wparam == kExitTimerId) {
        ExecuteForceExit(tracked_daemon_pid_);
        return 0;
      }
      break;
    case WM_MOVE:
      NotifyDesktopRect(false);
      break;
    case WM_EXITSIZEMOVE:
    case WM_DISPLAYCHANGE:
      NotifyDesktopRect(true);
      break;
    case WM_SETTINGCHANGE:
      if (wparam == SPI_SETDESKWALLPAPER && desktop_backdrop_active_) {
        RequestDesktopBackdropRefresh(nullptr);
      }
      break;
    case WM_SIZE:
      NotifyWindowState();
      if (wparam == SIZE_MINIMIZED) {
        NotifyVisibilityChanged(false);
        TrimProcessMemory();
      } else if (wparam == SIZE_RESTORED || wparam == SIZE_MAXIMIZED) {
        if (::IsWindowVisible(hwnd)) {
          NotifyVisibilityChanged(true);
        }
        NotifyDesktopRect(true);
      } else {
        NotifyDesktopRect(false);
      }
      break;
  }

  return Win32Window::MessageHandler(hwnd, message, wparam, lparam);
}
