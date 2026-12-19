#include "win32_window.h"

#include <dwmapi.h>
#include <flutter_windows.h>

#include <algorithm>
#include <cmath>
#include <cstdio>
#include <cstdlib>

#include "resource.h"
#include "utils.h"

namespace {

struct SavedWindowBounds {
  bool valid = false;
  LONG x = 0;
  LONG y = 0;
  LONG w = 0;
  LONG h = 0;
  UINT dpi = 96;
  bool maximized = false;
};

std::wstring WindowBoundsFilePath() {
  std::wstring home = GetZiAgentHomeW();
  if (home.empty()) return {};
  if (home.back() != L'\\' && home.back() != L'/') home.push_back(L'\\');
  return home + L"desktop_window.json";
}

bool ParseJsonInt(const std::string& json, const char* key, LONG* out) {
  std::string needle = std::string("\"") + key + "\"";
  size_t pos = json.find(needle);
  if (pos == std::string::npos) return false;
  size_t colon = json.find(':', pos + needle.size());
  if (colon == std::string::npos) return false;
  size_t cur = colon + 1;
  while (cur < json.size() && (json[cur] == ' ' || json[cur] == '\t')) ++cur;
  char* end_ptr = nullptr;
  long val = std::strtol(json.c_str() + cur, &end_ptr, 10);
  if (end_ptr == json.c_str() + cur) return false;
  *out = val;
  return true;
}

bool ParseJsonBool(const std::string& json, const char* key, bool* out) {
  std::string needle = std::string("\"") + key + "\"";
  size_t pos = json.find(needle);
  if (pos == std::string::npos) return false;
  size_t colon = json.find(':', pos + needle.size());
  if (colon == std::string::npos) return false;
  size_t cur = colon + 1;
  while (cur < json.size() && (json[cur] == ' ' || json[cur] == '\t')) ++cur;
  if (json.compare(cur, 4, "true") == 0) {
    *out = true;
    return true;
  }
  if (json.compare(cur, 5, "false") == 0) {
    *out = false;
    return true;
  }
  return false;
}

SavedWindowBounds LoadSavedWindowBounds() {
  SavedWindowBounds out;
  std::wstring path = WindowBoundsFilePath();
  if (path.empty()) return out;
  HANDLE h = ::CreateFileW(path.c_str(), GENERIC_READ, FILE_SHARE_READ, nullptr,
                           OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, nullptr);
  if (h == INVALID_HANDLE_VALUE) return out;
  char buf[1024] = {};
  DWORD read_bytes = 0;
  BOOL ok = ::ReadFile(h, buf, sizeof(buf) - 1, &read_bytes, nullptr);
  ::CloseHandle(h);
  if (!ok || read_bytes == 0) return out;
  std::string json(buf, read_bytes);
  LONG dpi_raw = 96;
  if (ParseJsonInt(json, "x", &out.x) && ParseJsonInt(json, "y", &out.y) &&
      ParseJsonInt(json, "w", &out.w) && ParseJsonInt(json, "h", &out.h) &&
      out.w >= 320 && out.h >= 280) {
    if (ParseJsonInt(json, "dpi", &dpi_raw) && dpi_raw >= 72 && dpi_raw <= 480) {
      out.dpi = static_cast<UINT>(dpi_raw);
    }
    ParseJsonBool(json, "maximized", &out.maximized);
    out.valid = true;
  }
  return out;
}

void ComputeMinTrackSize(HWND hwnd, long* min_w, long* min_h) {
  HMONITOR mon = hwnd != nullptr
      ? ::MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST)
      : ::MonitorFromPoint(POINT{0, 0}, MONITOR_DEFAULTTOPRIMARY);
  MONITORINFO mi{};
  mi.cbSize = sizeof(mi);
  long work_w = 1920;
  long work_h = 1080;
  if (::GetMonitorInfoW(mon, &mi)) {
    work_w = std::max<long>(360L, mi.rcWork.right - mi.rcWork.left);
    work_h = std::max<long>(300L, mi.rcWork.bottom - mi.rcWork.top);
  }
  UINT dpi = hwnd != nullptr ? FlutterDesktopGetDpiForHWND(hwnd)
                             : FlutterDesktopGetDpiForMonitor(mon);
  double scale = dpi > 0 ? dpi / 96.0 : 1.0;
  // 520x440 logical DIP baseline unlocks 50/50 Windows Snap on 1080p/2K/4K and
  // gracefully shrinks further on high-DPI small laptop displays.
  *min_w = std::min<long>(static_cast<long>(std::lround(520.0 * scale)),
                          std::max<long>(320L, work_w * 75 / 100));
  *min_h = std::min<long>(static_cast<long>(std::lround(440.0 * scale)),
                          std::max<long>(280L, work_h * 80 / 100));
}

/// Window attribute that enables dark mode window decorations.
///
/// Redefined in case the developer's machine has a Windows SDK older than
/// version 10.0.22000.0.
/// See: https://docs.microsoft.com/windows/win32/api/dwmapi/ne-dwmapi-dwmwindowattribute
#ifndef DWMWA_USE_IMMERSIVE_DARK_MODE
#define DWMWA_USE_IMMERSIVE_DARK_MODE 20
#endif
#ifndef DWMWA_WINDOW_CORNER_PREFERENCE
#define DWMWA_WINDOW_CORNER_PREFERENCE 33
#endif
#ifndef DWMWCP_ROUND
#define DWMWCP_ROUND 2
#endif
#ifndef DWMWCP_DONOTROUND
#define DWMWCP_DONOTROUND 1
#endif

constexpr const wchar_t kWindowClassName[] = L"FLUTTER_RUNNER_WIN32_WINDOW";

/// Registry key for app theme preference.
///
/// A value of 0 indicates apps should use dark mode. A non-zero or missing
/// value indicates apps should use light mode.
constexpr const wchar_t kGetPreferredBrightnessRegKey[] =
  L"Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize";
constexpr const wchar_t kGetPreferredBrightnessRegValue[] = L"AppsUseLightTheme";

// The number of Win32Window objects that currently exist.
static int g_active_window_count = 0;

using EnableNonClientDpiScaling = BOOL __stdcall(HWND hwnd);

// Scale helper to convert logical scaler values to physical using passed in
// scale factor
int Scale(int source, double scale_factor) {
  return static_cast<int>(source * scale_factor);
}

// Dynamically loads the |EnableNonClientDpiScaling| from the User32 module.
// This API is only needed for PerMonitor V1 awareness mode.
void EnableFullDpiSupportIfAvailable(HWND hwnd) {
  HMODULE user32_module = LoadLibraryA("User32.dll");
  if (!user32_module) {
    return;
  }
  auto enable_non_client_dpi_scaling =
      reinterpret_cast<EnableNonClientDpiScaling*>(
          GetProcAddress(user32_module, "EnableNonClientDpiScaling"));
  if (enable_non_client_dpi_scaling != nullptr) {
    enable_non_client_dpi_scaling(hwnd);
  }
  FreeLibrary(user32_module);
}

}  // namespace

// Manages the Win32Window's window class registration.
class WindowClassRegistrar {
 public:
  ~WindowClassRegistrar() = default;

  // Returns the singleton registrar instance.
  static WindowClassRegistrar* GetInstance() {
    if (!instance_) {
      instance_ = new WindowClassRegistrar();
    }
    return instance_;
  }

  // Returns the name of the window class, registering the class if it hasn't
  // previously been registered.
  const wchar_t* GetWindowClass();

  // Unregisters the window class. Should only be called if there are no
  // instances of the window.
  void UnregisterWindowClass();

 private:
  WindowClassRegistrar() = default;

  static WindowClassRegistrar* instance_;

  bool class_registered_ = false;
};

WindowClassRegistrar* WindowClassRegistrar::instance_ = nullptr;

const wchar_t* WindowClassRegistrar::GetWindowClass() {
  if (!class_registered_) {
    WNDCLASS window_class{};
    window_class.hCursor = LoadCursor(nullptr, IDC_ARROW);
    window_class.lpszClassName = kWindowClassName;
    window_class.style = CS_HREDRAW | CS_VREDRAW;
    window_class.cbClsExtra = 0;
    window_class.cbWndExtra = 0;
    window_class.hInstance = GetModuleHandle(nullptr);
    window_class.hIcon =
        LoadIcon(window_class.hInstance, MAKEINTRESOURCE(IDI_APP_ICON));
    window_class.hbrBackground = 0;
    window_class.lpszMenuName = nullptr;
    window_class.lpfnWndProc = Win32Window::WndProc;
    RegisterClass(&window_class);
    class_registered_ = true;
  }
  return kWindowClassName;
}

void WindowClassRegistrar::UnregisterWindowClass() {
  UnregisterClass(kWindowClassName, nullptr);
  class_registered_ = false;
}

Win32Window::Win32Window() {
  ++g_active_window_count;
}

Win32Window::~Win32Window() {
  --g_active_window_count;
  Destroy();
}

// Window corners: slight OS rounding in windowed (small-window) mode for a
// windowed look; square while maximized so the pane fills edge to edge.
void ApplyWindowCornerPreference(HWND hwnd, bool effective_maximized) {
  if (!hwnd) return;
  DWORD pref = effective_maximized ? DWMWCP_DONOTROUND : DWMWCP_ROUND;
  DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &pref, sizeof(pref));
}

bool Win32Window::Create(const std::wstring& title,
                         const Point& origin,
                         const Size& size,
                         bool restore_saved) {
  Destroy();
  persist_bounds_ = restore_saved;
  start_maximized_ = false;
  was_maximized_ = false;
  has_normal_rect_ = false;

  const wchar_t* window_class =
      WindowClassRegistrar::GetInstance()->GetWindowClass();

  SavedWindowBounds saved =
      restore_saved ? LoadSavedWindowBounds() : SavedWindowBounds{};

  HMONITOR monitor = nullptr;
  if (saved.valid) {
    RECT saved_rc{saved.x, saved.y, saved.x + saved.w, saved.y + saved.h};
    monitor = ::MonitorFromRect(&saved_rc, MONITOR_DEFAULTTONULL);
  }
  if (monitor == nullptr) {
    const POINT target_point = {static_cast<LONG>(origin.x),
                                static_cast<LONG>(origin.y)};
    monitor = ::MonitorFromPoint(target_point, MONITOR_DEFAULTTONEAREST);
  }

  MONITORINFO mi{};
  mi.cbSize = sizeof(mi);
  RECT work{0, 0, 1920, 1080};
  if (::GetMonitorInfoW(monitor, &mi)) {
    work = mi.rcWork;
  }
  LONG work_w = std::max<LONG>(360L, work.right - work.left);
  LONG work_h = std::max<LONG>(300L, work.bottom - work.top);

  UINT dpi = FlutterDesktopGetDpiForMonitor(monitor);
  double scale_factor = dpi > 0 ? dpi / 96.0 : 1.0;

  LONG min_w = std::min<LONG>(static_cast<LONG>(std::lround(520.0 * scale_factor)),
                              std::max<LONG>(320L, work_w * 75 / 100));
  LONG min_h = std::min<LONG>(static_cast<LONG>(std::lround(440.0 * scale_factor)),
                              std::max<LONG>(280L, work_h * 80 / 100));

  LONG phys_x = work.left + Scale(origin.x, scale_factor);
  LONG phys_y = work.top + Scale(origin.y, scale_factor);
  LONG phys_w = Scale(size.width, scale_factor);
  LONG phys_h = Scale(size.height, scale_factor);

  if (saved.valid) {
    double ratio = (saved.dpi > 0 && dpi > 0) ? static_cast<double>(dpi) / saved.dpi : 1.0;
    phys_w = static_cast<LONG>(std::lround(saved.w * ratio));
    phys_h = static_cast<LONG>(std::lround(saved.h * ratio));
    phys_w = std::clamp(phys_w, min_w, work_w);
    phys_h = std::clamp(phys_h, min_h, work_h);
    phys_x = std::clamp(saved.x, work.left, std::max(work.left, work.right - phys_w));
    phys_y = std::clamp(saved.y, work.top, std::max(work.top, work.bottom - phys_h));
    start_maximized_ = saved.maximized;
    was_maximized_ = saved.maximized;
  } else {
    LONG max_init_w = std::max(min_w, static_cast<LONG>(std::lround(work_w * 0.94)));
    LONG max_init_h = std::max(min_h, static_cast<LONG>(std::lround(work_h * 0.94)));
    phys_w = std::clamp(phys_w, min_w, max_init_w);
    phys_h = std::clamp(phys_h, min_h, max_init_h);
    if (!restore_saved) {
      // Offset secondary --new-window slightly while keeping fully inside work area.
      phys_x += Scale(28, scale_factor);
      phys_y += Scale(28, scale_factor);
    }
    if (phys_x < work.left || phys_x + phys_w > work.right) {
      phys_x = work.left + (work_w - phys_w) / 2;
    }
    if (phys_y < work.top || phys_y + phys_h > work.bottom) {
      phys_y = work.top + (work_h - phys_h) / 2;
    }
  }

  normal_rect_ = RECT{phys_x, phys_y, phys_x + phys_w, phys_y + phys_h};
  normal_dpi_ = dpi > 0 ? dpi : 96;
  has_normal_rect_ = true;

  HWND window = CreateWindow(
      window_class, title.c_str(), WS_OVERLAPPEDWINDOW,
      phys_x, phys_y, phys_w, phys_h,
      nullptr, nullptr, GetModuleHandle(nullptr), this);

  if (!window) {
    return false;
  }

  // Windowed mode gets the OS slight rounding (window-like look); maximized
  // mode goes square (see ApplyWindowCornerPreference, also refreshed on WM_SIZE).
  // Frameless shadow and Aero Snap behavior are unchanged.
  ApplyWindowCornerPreference(window, IsEffectiveMaximized(window));
  MARGINS margins = {0, 0, 0, 1};
  DwmExtendFrameIntoClientArea(window, &margins);
  SetWindowPos(window, nullptr, 0, 0, 0, 0,
               SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER);

  UpdateTheme(window);

  return OnCreate();
}

bool Win32Window::Show() {
  bool maximize = start_maximized_;
  start_maximized_ = false;
  if (maximize) ApplyManualMaximize(window_handle_, true);
  return ShowWindow(window_handle_, SW_SHOWNORMAL);
}

bool Win32Window::IsEffectiveMaximized(HWND hwnd) const {
  return manual_maximized_ || (hwnd != nullptr && ::IsZoomed(hwnd) != 0);
}

void Win32Window::ApplyManualMaximize(HWND hwnd, bool maximize) {
  if (hwnd == nullptr || !::IsWindow(hwnd)) return;
  if (maximize) {
    if (IsEffectiveMaximized(hwnd)) return;
    CaptureNormalBounds(hwnd);
    HMONITOR mon = ::MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
    MONITORINFO mi{};
    mi.cbSize = sizeof(mi);
    if (!::GetMonitorInfoW(mon, &mi)) return;
    manual_maximized_ = true;
    was_maximized_ = true;
    // This window claims the whole window rect as its client area in
    // WM_NCCALCSIZE (no system caption/border is reserved): manual maximize
    // must place the window rect exactly on the work area. Inflating by the
    // system frame borders (as a real maximized rect would) pushes the
    // window past every screen edge, so the edges get cropped by the screen
    // and the content looks zoomed in.
    ::SetWindowPos(hwnd, nullptr, mi.rcWork.left, mi.rcWork.top,
                   mi.rcWork.right - mi.rcWork.left,
                   mi.rcWork.bottom - mi.rcWork.top, SWP_NOZORDER);
    SaveWindowBounds();
  } else {
    if (!manual_maximized_) return;
    manual_maximized_ = false;
    if (has_normal_rect_) {
      ::SetWindowPos(hwnd, nullptr, normal_rect_.left, normal_rect_.top,
                     normal_rect_.right - normal_rect_.left,
                     normal_rect_.bottom - normal_rect_.top, SWP_NOZORDER);
    }
    was_maximized_ = false;
    SaveWindowBounds();
  }
}

void Win32Window::CaptureNormalBounds(HWND hwnd) {
  if (hwnd == nullptr || !::IsWindow(hwnd)) return;
  if (::IsIconic(hwnd)) return;
  if (IsEffectiveMaximized(hwnd)) {
    was_maximized_ = true;
    return;
  }
  RECT rc{};
  if (::GetWindowRect(hwnd, &rc) && (rc.right - rc.left) >= 320 &&
      (rc.bottom - rc.top) >= 280) {
    normal_rect_ = rc;
    UINT dpi = FlutterDesktopGetDpiForHWND(hwnd);
    if (dpi > 0) normal_dpi_ = dpi;
    has_normal_rect_ = true;
    was_maximized_ = false;
  }
}

void Win32Window::SaveWindowBounds() const {
  if (!persist_bounds_ || !has_normal_rect_) return;
  std::wstring path = WindowBoundsFilePath();
  if (path.empty()) return;
  size_t slash = path.find_last_of(L"\\/");
  if (slash != std::wstring::npos) {
    ::CreateDirectoryW(path.substr(0, slash).c_str(), nullptr);
  }
  char json[256];
  int len = std::snprintf(
      json, sizeof(json),
      "{\"x\":%ld,\"y\":%ld,\"w\":%ld,\"h\":%ld,\"dpi\":%u,\"maximized\":%s}\n",
      normal_rect_.left, normal_rect_.top,
      normal_rect_.right - normal_rect_.left,
      normal_rect_.bottom - normal_rect_.top,
      static_cast<unsigned>(normal_dpi_),
      was_maximized_ ? "true" : "false");
  if (len <= 0) return;
  HANDLE h = ::CreateFileW(path.c_str(), GENERIC_WRITE, 0, nullptr,
                           CREATE_ALWAYS, FILE_ATTRIBUTE_NORMAL, nullptr);
  if (h != INVALID_HANDLE_VALUE) {
    DWORD written = 0;
    ::WriteFile(h, json, static_cast<DWORD>(len), &written, nullptr);
    ::CloseHandle(h);
  }
}

// static
LRESULT CALLBACK Win32Window::WndProc(HWND const window,
                                      UINT const message,
                                      WPARAM const wparam,
                                      LPARAM const lparam) noexcept {
  if (message == WM_NCCREATE) {
    auto window_struct = reinterpret_cast<CREATESTRUCT*>(lparam);
    SetWindowLongPtr(window, GWLP_USERDATA,
                     reinterpret_cast<LONG_PTR>(window_struct->lpCreateParams));

    auto that = static_cast<Win32Window*>(window_struct->lpCreateParams);
    EnableFullDpiSupportIfAvailable(window);
    that->window_handle_ = window;
  } else if (Win32Window* that = GetThisFromHandle(window)) {
    return that->MessageHandler(window, message, wparam, lparam);
  }

  return DefWindowProc(window, message, wparam, lparam);
}

LRESULT Win32Window::HitTestResizeBorder(HWND hwnd, POINT pt) {
  if (hwnd == nullptr || IsEffectiveMaximized(hwnd)) {
    return HTNOWHERE;
  }
  RECT rc{};
  if (!::GetWindowRect(hwnd, &rc)) {
    return HTNOWHERE;
  }
  if (pt.x < rc.left || pt.x >= rc.right || pt.y < rc.top || pt.y >= rc.bottom) {
    return HTNOWHERE;
  }

  UINT dpi = FlutterDesktopGetDpiForHWND(hwnd);
  double scale = dpi > 0 ? dpi / 96.0 : 1.0;
  LONG border = std::max<LONG>(6, static_cast<LONG>(std::lround(7.0 * scale)));
  LONG corner = std::max<LONG>(12, static_cast<LONG>(std::lround(14.0 * scale)));

  bool on_left = pt.x < rc.left + border;
  bool on_right = pt.x >= rc.right - border;
  bool on_top = pt.y < rc.top + border;
  bool on_bottom = pt.y >= rc.bottom - border;
  if (!on_left && !on_right && !on_top && !on_bottom) {
    return HTNOWHERE;
  }

  bool near_left = pt.x < rc.left + corner;
  bool near_right = pt.x >= rc.right - corner;
  bool near_top = pt.y < rc.top + corner;
  bool near_bottom = pt.y >= rc.bottom - corner;

  if ((on_top && near_left) || (on_left && near_top)) return HTTOPLEFT;
  if ((on_top && near_right) || (on_right && near_top)) return HTTOPRIGHT;
  if ((on_bottom && near_left) || (on_left && near_bottom)) return HTBOTTOMLEFT;
  if ((on_bottom && near_right) || (on_right && near_bottom)) return HTBOTTOMRIGHT;
  if (on_left) return HTLEFT;
  if (on_right) return HTRIGHT;
  if (on_top) return HTTOP;
  return HTBOTTOM;
}

LRESULT
Win32Window::MessageHandler(HWND hwnd,
                            UINT const message,
                            WPARAM const wparam,
                            LPARAM const lparam) noexcept {
  switch (message) {
    case WM_DESTROY:
      CaptureNormalBounds(hwnd);
      SaveWindowBounds();
      window_handle_ = nullptr;
      Destroy();
      if (quit_on_close_) {
        PostQuitMessage(0);
      }
      return 0;

    case WM_DPICHANGED: {
      auto newRectSize = reinterpret_cast<RECT*>(lparam);
      LONG newWidth = newRectSize->right - newRectSize->left;
      LONG newHeight = newRectSize->bottom - newRectSize->top;

      SetWindowPos(hwnd, nullptr, newRectSize->left, newRectSize->top, newWidth,
                   newHeight, SWP_NOZORDER | SWP_NOACTIVATE);
      CaptureNormalBounds(hwnd);
      return 0;
    }
    case WM_NCCALCSIZE: {
      if (wparam == TRUE && lparam != 0) {
        auto* params = reinterpret_cast<NCCALCSIZE_PARAMS*>(lparam);
        if (IsZoomed(hwnd)) {
          int pad = GetSystemMetrics(SM_CXPADDEDBORDER);
          int bx = GetSystemMetrics(SM_CXSIZEFRAME) + pad;
          int by = GetSystemMetrics(SM_CYSIZEFRAME) + pad;
          params->rgrc[0].left += bx;
          params->rgrc[0].top += by;
          params->rgrc[0].right -= bx;
          params->rgrc[0].bottom -= by;
        }
        return 0;
      }
      break;
    }

    case WM_NCHITTEST: {
      POINT pt = {static_cast<LONG>(static_cast<short>(LOWORD(lparam))),
                  static_cast<LONG>(static_cast<short>(HIWORD(lparam)))};
      LRESULT hit = HitTestResizeBorder(hwnd, pt);
      if (hit != HTNOWHERE) {
        return hit;
      }
      break;
    }

    case WM_GETMINMAXINFO: {
      auto* mmi = reinterpret_cast<MINMAXINFO*>(lparam);
      long min_w = 520;
      long min_h = 440;
      ComputeMinTrackSize(hwnd, &min_w, &min_h);
      mmi->ptMinTrackSize.x = min_w;
      mmi->ptMinTrackSize.y = min_h;
      return 0;
    }

    case WM_EXITSIZEMOVE: {
      CaptureNormalBounds(hwnd);
      SaveWindowBounds();
      return 0;
    }

    case WM_SIZE: {
      RECT rect = GetClientArea();
      if (child_content_ != nullptr) {
        // Size and position the child window.
        MoveWindow(child_content_, rect.left, rect.top, rect.right - rect.left,
                   rect.bottom - rect.top, TRUE);
      }
      if (wparam == SIZE_MAXIMIZED || wparam == SIZE_RESTORED) {
        ApplyWindowCornerPreference(hwnd, IsEffectiveMaximized(hwnd));
        bool was_max = was_maximized_;
        CaptureNormalBounds(hwnd);
        if (was_max != was_maximized_) {
          SaveWindowBounds();
        }
      }
      return 0;
    }

    case WM_ACTIVATE:
      if (LOWORD(wparam) != WA_INACTIVE && child_content_ != nullptr) {
        SetFocus(child_content_);
      }
      return 0;

    case WM_DWMCOLORIZATIONCOLORCHANGED:
      UpdateTheme(hwnd);
      return 0;
  }

  return DefWindowProc(window_handle_, message, wparam, lparam);
}

void Win32Window::Destroy() {
  if (window_handle_) {
    CaptureNormalBounds(window_handle_);
    SaveWindowBounds();
  }
  OnDestroy();

  if (window_handle_) {
    DestroyWindow(window_handle_);
    window_handle_ = nullptr;
  }
  if (g_active_window_count == 0) {
    WindowClassRegistrar::GetInstance()->UnregisterWindowClass();
  }
}

Win32Window* Win32Window::GetThisFromHandle(HWND const window) noexcept {
  return reinterpret_cast<Win32Window*>(
      GetWindowLongPtr(window, GWLP_USERDATA));
}

void Win32Window::SetChildContent(HWND content) {
  child_content_ = content;
  SetParent(content, window_handle_);
  RECT frame = GetClientArea();

  MoveWindow(content, frame.left, frame.top, frame.right - frame.left,
             frame.bottom - frame.top, true);

  SetFocus(child_content_);
}

RECT Win32Window::GetClientArea() {
  RECT frame;
  GetClientRect(window_handle_, &frame);
  return frame;
}

HWND Win32Window::GetHandle() {
  return window_handle_;
}

void Win32Window::SetQuitOnClose(bool quit_on_close) {
  quit_on_close_ = quit_on_close;
}

bool Win32Window::OnCreate() {
  // No-op; provided for subclasses.
  return true;
}

void Win32Window::OnDestroy() {
  // No-op; provided for subclasses.
}

void Win32Window::UpdateTheme(HWND const window) {
  DWORD light_mode;
  DWORD light_mode_size = sizeof(light_mode);
  LSTATUS result = RegGetValue(HKEY_CURRENT_USER, kGetPreferredBrightnessRegKey,
                               kGetPreferredBrightnessRegValue,
                               RRF_RT_REG_DWORD, nullptr, &light_mode,
                               &light_mode_size);

  if (result == ERROR_SUCCESS) {
    BOOL enable_dark_mode = light_mode == 0;
    DwmSetWindowAttribute(window, DWMWA_USE_IMMERSIVE_DARK_MODE,
                          &enable_dark_mode, sizeof(enable_dark_mode));
  }
}
