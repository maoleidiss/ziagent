#ifndef RUNNER_PREVIEW_NATIVE_H_
#define RUNNER_PREVIEW_NATIVE_H_

#include <windows.h>
#include <cstdint>
#include <functional>
#include <string>
#include <vector>

struct PdfPageSizePt {
  double width_pt = 595.0;
  double height_pt = 842.0;
};

struct PdfInfoResult {
  bool ok = false;
  bool is_encrypted = false;
  int page_count = 0;
  std::vector<PdfPageSizePt> pages;
  std::string error;
};

struct PdfRenderResult {
  bool ok = false;
  int page_count = 0;
  int page_index = 0;
  std::vector<uint8_t> png;
  std::string error;
};

struct DesktopBackdropResult {
  bool ok = false;
  std::vector<uint8_t> png;
  int width = 0;
  int height = 0;
};

// Asynchronous PDF inspection and rendering backed by a dedicated WinRT MTA
// worker thread. Opens PDFs strictly from memory streams (zero disk locking).
void GetPdfInfoAsyncNative(const std::string& path_utf8,
                           std::function<void(PdfInfoResult)> cb);

void RenderPdfPageAsyncNative(const std::string& path_utf8,
                              int page_index,
                              uint32_t target_width_px,
                              std::function<void(PdfRenderResult)> cb);

void CaptureDesktopBackdropAsyncNative(
    const std::wstring& wallpaper_path,
    std::function<void(DesktopBackdropResult)> cb);

void ClosePdfDocCacheNative(const std::string& path_utf8);
void ShutdownPdfWorkerNative();

#endif  // RUNNER_PREVIEW_NATIVE_H_
