#ifndef RUNNER_FLUTTER_WINDOW_H_
#define RUNNER_FLUTTER_WINDOW_H_

#include <flutter/dart_project.h>
#include <flutter/encodable_value.h>
#include <flutter/flutter_view_controller.h>
#include <flutter/method_channel.h>

#include <deque>
#include <imm.h>
#include <memory>
#include <optional>
#include <string>
#include <unordered_map>

#include "preview_native.h"
#include "win32_window.h"

class FlutterWindow : public Win32Window {
 public:
  explicit FlutterWindow(const flutter::DartProject& project,
                         bool allow_a11y = false,
                         bool is_secondary_window = false);
  virtual ~FlutterWindow();

 protected:
  bool OnCreate() override;
  void OnDestroy() override;
  LRESULT MessageHandler(HWND window, UINT const message, WPARAM const wparam,
                         LPARAM const lparam) noexcept override;

 private:
  static LRESULT CALLBACK ChildViewSubclassProc(HWND hwnd, UINT message,
                                                WPARAM wparam, LPARAM lparam,
                                                UINT_PTR subclass_id,
                                                DWORD_PTR ref_data);
  void SetupWindowChannel();
  void NotifyWindowState();
  void NotifyVisibilityChanged(bool visible);
  void NotifyDesktopRect(bool force = false);
  void RequestDesktopBackdropRefresh(
      std::unique_ptr<flutter::MethodResult<flutter::EncodableValue>> pending_result = nullptr);
  void AddTrayIcon(bool show_balloon = false, const wchar_t* title = nullptr,
                   const wchar_t* body = nullptr);
  void RemoveTrayIcon();
  void ShowTrayMenu();
  void RestoreFromTray();
  void HideToTray();
  void BeginQuitAll();
  void ExecuteForceExit(DWORD daemon_pid);
  bool IsSameZiAgentWindow(HWND candidate);
  void RenderAndShowCrossDragPill(POINT cursor_pt, bool has_target, UINT dpi);
  void HideCrossDragPill();
  void DestroyCrossDragPill();
  void CancelCrossWindowDragOnCaptureLost();
  // Keyboard-layout drift takeover shared by the top-level window proc and
  // the FLUTTERVIEW child subclass proc (keyboard focus normally lives on
  // the child, so intercepting only the top level is unreachable).
  // Returns a result when the message is consumed; nullopt to pass through.
  std::optional<LRESULT> HandleKeyboardLayoutTakeover(HWND hwnd, UINT message,
                                                       WPARAM wparam, LPARAM lparam);

  flutter::DartProject project_;
  std::unique_ptr<flutter::FlutterViewController> flutter_controller_;
  std::unique_ptr<flutter::MethodChannel<flutter::EncodableValue>> window_channel_;
  HWND child_view_hwnd_ = nullptr;
  HWND cross_pill_hwnd_ = nullptr;
  HICON tray_icon_ = nullptr;
  UINT wm_taskbar_created_ = 0;
  UINT wm_activate_instance_ = 0;
  UINT wm_quit_all_ = 0;
  UINT wm_cross_tab_ping_ = 0;
  DWORD tracked_daemon_pid_ = 0;
  bool allow_a11y_ = false;
  bool is_secondary_window_ = false;
  bool logged_a11y_guard_ = false;
  bool destroying_ = false;
  bool last_maximized_ = false;
  bool last_visible_ = true;
  bool tray_added_ = false;
  bool closing_all_ = false;
  bool force_exit_ = false;
  bool desktop_backdrop_active_ = false;
  bool shown_tray_balloon_ = false;
  bool cross_drag_active_ = false;
  bool cross_drag_dark_ = false;
  bool cross_drag_en_ = false;
  bool cross_drag_was_outside_ = false;
  bool cross_pill_has_target_ = false;
  UINT cross_pill_dpi_ = 0;
  HKL startup_keyboard_layout_ = nullptr;
  struct PendingKeyboardChar {
    UINT vk;
    ULONGLONG tick_ms;
    wchar_t ch = 0;
    std::string utf8;
    bool drift = false;
    bool ime_converts = false;
  };
  std::deque<PendingKeyboardChar> keyboard_layout_pending_;
  bool keyboard_drift_logged_ = false;
  // VK_PACKET (UU remote unicode injection) state: IME context detached at
  // packet keydown, restored when the paired WM_CHAR is dispatched.
  HIMC packet_saved_ime_ = nullptr;
  bool packet_detached_ = false;
  bool packet_pending_ = false;
  ULONGLONG packet_tick_ms_ = 0;
  std::wstring packet_forwarded_;
  HWND cross_drag_target_hwnd_ = nullptr;
  std::string cross_drag_payload_json_;
  std::wstring cross_drag_title_;
  std::unordered_map<HWND, bool> cross_drag_verified_hwnds_;
  ULONGLONG last_desktop_rect_tick_ = 0;
  double last_desktop_rect_[4] = {-1.0, -1.0, -1.0, -1.0};
  HMONITOR last_backdrop_monitor_ = nullptr;
};

#endif  // RUNNER_FLUTTER_WINDOW_H_
