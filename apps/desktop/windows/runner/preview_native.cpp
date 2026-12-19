#include "preview_native.h"

#include "utils.h"

#include <roapi.h>
#include <wincodec.h>
#include <windows.data.pdf.h>
#include <windows.foundation.h>
#include <windows.storage.streams.h>
#include <wrl/client.h>

#include <algorithm>
#include <atomic>
#include <chrono>
#include <condition_variable>
#include <cstring>
#include <deque>
#include <memory>
#include <mutex>
#include <string>
#include <thread>
#include <vector>

namespace {

using Microsoft::WRL::ComPtr;
using ABI::Windows::Data::Pdf::IPdfDocument;
using ABI::Windows::Data::Pdf::IPdfDocumentStatics;
using ABI::Windows::Data::Pdf::IPdfPage;
using ABI::Windows::Data::Pdf::IPdfPageRenderOptions;
using ABI::Windows::Foundation::IAsyncAction;
using ABI::Windows::Foundation::IAsyncActionCompletedHandler;
using ABI::Windows::Foundation::IAsyncOperation;
using ABI::Windows::Foundation::IAsyncOperationCompletedHandler;
using ABI::Windows::Foundation::IAsyncOperationWithProgress;
using ABI::Windows::Foundation::IAsyncOperationWithProgressCompletedHandler;
using ABI::Windows::Foundation::Size;
using ABI::Windows::Storage::Streams::IBuffer;
using ABI::Windows::Storage::Streams::IBufferFactory;
using ABI::Windows::Storage::Streams::IInputStream;
using ABI::Windows::Storage::Streams::IOutputStream;
using ABI::Windows::Storage::Streams::IRandomAccessStream;
using ABI::Windows::Storage::Streams::InputStreamOptions_None;

constexpr uint64_t kMaxPdfFileBytes = 256ULL * 1024ULL * 1024ULL;
constexpr double kPointsPerDip = 72.0 / 96.0;

std::wstring Utf8ToWideStr(const std::string& utf8) {
  if (utf8.empty()) return {};
  int len = ::MultiByteToWideChar(CP_UTF8, 0, utf8.c_str(), -1, nullptr, 0);
  if (len <= 1) return {};
  std::wstring out(static_cast<size_t>(len - 1), L'\0');
  ::MultiByteToWideChar(CP_UTF8, 0, utf8.c_str(), -1, out.data(), len - 1);
  return out;
}

template <typename TBase, typename TAsync>
class SyncWinRtHandler : public TBase {
 public:
  SyncWinRtHandler()
      : ref_(1), event_(::CreateEventW(nullptr, TRUE, FALSE, nullptr)) {}
  ~SyncWinRtHandler() {
    if (event_) ::CloseHandle(event_);
  }
  HRESULT WaitOn(TAsync* op, const char* stage = "winrt") {
    if (!op) return E_POINTER;
    HRESULT hr = op->put_Completed(this);
    if (FAILED(hr)) {
      NativeLog("WARN", std::string("pdf-winrt ") + stage + " put_Completed hr=" + std::to_string(static_cast<long>(hr)));
      return hr;
    }
    const auto t0 = std::chrono::steady_clock::now();
    DWORD wr = ::WaitForSingleObject(event_, 10000);
    const auto ms = std::chrono::duration_cast<std::chrono::milliseconds>(std::chrono::steady_clock::now() - t0).count();
    NativeLog(wr == WAIT_OBJECT_0 ? "INFO" : "WARN",
              std::string("pdf-winrt ") + stage + " wait_ms=" + std::to_string(ms) + " wr=" + std::to_string(wr) + " hr=" + std::to_string(static_cast<long>(hr_)));
    return hr_;
  }
  HRESULT STDMETHODCALLTYPE QueryInterface(REFIID riid, void** ppv) override {
    if (!ppv) return E_POINTER;
    if (riid == IID_IUnknown || riid == __uuidof(TBase)) {
      *ppv = static_cast<TBase*>(this);
      AddRef();
      return S_OK;
    }
    *ppv = nullptr;
    return E_NOINTERFACE;
  }
  ULONG STDMETHODCALLTYPE AddRef() override { return ++ref_; }
  ULONG STDMETHODCALLTYPE Release() override {
    ULONG n = --ref_;
    if (n == 0) delete this;
    return n;
  }
  HRESULT STDMETHODCALLTYPE Invoke(TAsync*,
                                   ABI::Windows::Foundation::AsyncStatus st) override {
    hr_ = (st == ABI::Windows::Foundation::AsyncStatus::Completed) ? S_OK : E_FAIL;
    ::SetEvent(event_);
    return S_OK;
  }

 private:
  std::atomic<ULONG> ref_;
  HANDLE event_;
  HRESULT hr_ = E_FAIL;
};

struct HStringHolder {
  HSTRING value = nullptr;
  explicit HStringHolder(const wchar_t* s) {
    if (s) ::WindowsCreateString(s, static_cast<UINT32>(wcslen(s)), &value);
  }
  ~HStringHolder() {
    if (value) ::WindowsDeleteString(value);
  }
};

struct IBufByteAccess : public IUnknown {
  virtual HRESULT STDMETHODCALLTYPE Buffer(byte** value) = 0;
};

const GUID kIidBufBytes = {
    0x905a0fef, 0xbc53, 0x11df, {0x8c, 0x49, 0x00, 0x1e, 0x4f, 0xc6, 0x86, 0xda}};

bool ReadFileSharedToMemory(const std::wstring& wpath,
                            std::vector<uint8_t>* out_bytes,
                            uint64_t* out_size,
                            uint64_t* out_mtime,
                            std::string* out_err) {
  HANDLE h = ::CreateFileW(
      wpath.c_str(), GENERIC_READ,
      FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, nullptr,
      OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL | FILE_FLAG_SEQUENTIAL_SCAN, nullptr);
  if (h == INVALID_HANDLE_VALUE) {
    if (out_err) *out_err = "Failed to open PDF file";
    return false;
  }
  BY_HANDLE_FILE_INFORMATION info{};
  if (!::GetFileInformationByHandle(h, &info)) {
    ::CloseHandle(h);
    if (out_err) *out_err = "Failed to stat PDF file";
    return false;
  }
  uint64_t file_size = (static_cast<uint64_t>(info.nFileSizeHigh) << 32) |
                       static_cast<uint64_t>(info.nFileSizeLow);
  uint64_t mtime = (static_cast<uint64_t>(info.ftLastWriteTime.dwHighDateTime) << 32) |
                   static_cast<uint64_t>(info.ftLastWriteTime.dwLowDateTime);
  if (out_size) *out_size = file_size;
  if (out_mtime) *out_mtime = mtime;

  if (file_size == 0) {
    ::CloseHandle(h);
    if (out_err) *out_err = "PDF file is empty";
    return false;
  }
  if (file_size > kMaxPdfFileBytes) {
    ::CloseHandle(h);
    if (out_err) *out_err = "PDF file exceeds 256 MB limit";
    return false;
  }
  if (out_bytes) {
    out_bytes->resize(static_cast<size_t>(file_size));
    size_t offset = 0;
    while (offset < out_bytes->size()) {
      DWORD to_read = static_cast<DWORD>(
          std::min<size_t>(out_bytes->size() - offset, 4u * 1024u * 1024u));
      DWORD did_read = 0;
      if (!::ReadFile(h, out_bytes->data() + offset, to_read, &did_read, nullptr)) {
        ::CloseHandle(h);
        out_bytes->clear();
        if (out_err) *out_err = "Failed to read PDF bytes";
        return false;
      }
      if (did_read == 0) break;
      offset += did_read;
    }
    out_bytes->resize(offset);
  }
  ::CloseHandle(h);
  return true;
}

bool StatFileShared(const std::wstring& wpath, uint64_t* out_size, uint64_t* out_mtime) {
  WIN32_FILE_ATTRIBUTE_DATA data{};
  if (!::GetFileAttributesExW(wpath.c_str(), GetFileExInfoStandard, &data)) {
    return false;
  }
  if (out_size) {
    *out_size = (static_cast<uint64_t>(data.nFileSizeHigh) << 32) |
                static_cast<uint64_t>(data.nFileSizeLow);
  }
  if (out_mtime) {
    *out_mtime = (static_cast<uint64_t>(data.ftLastWriteTime.dwHighDateTime) << 32) |
                 static_cast<uint64_t>(data.ftLastWriteTime.dwLowDateTime);
  }
  return true;
}

struct CachedPdfDoc {
  std::string path_utf8;
  uint64_t file_size = 0;
  uint64_t mtime = 0;
  ComPtr<IPdfDocument> doc;
  std::vector<PdfPageSizePt> pages;
};

class PdfWorker {
 public:
  static PdfWorker& Instance() {
    static PdfWorker inst;
    return inst;
  }

  void Enqueue(std::function<void()> fn) {
    std::lock_guard<std::mutex> lk(mu_);
    if (stopping_) return;
    if (!started_) {
      started_ = true;
      worker_ = std::thread([this]() { RunLoop(); });
    }
    tasks_.push_back(std::move(fn));
    cv_.notify_one();
  }

  void InvalidatePath(const std::string& path_utf8) {
    Enqueue([this, path_utf8]() {
      cache_.erase(
          std::remove_if(cache_.begin(), cache_.end(),
                         [&](const CachedPdfDoc& c) { return c.path_utf8 == path_utf8; }),
          cache_.end());
    });
  }

  void Shutdown() {
    std::thread to_join;
    {
      std::lock_guard<std::mutex> lk(mu_);
      if (!started_) return;
      stopping_ = true;
      tasks_.clear();
      cv_.notify_all();
      to_join = std::move(worker_);
      started_ = false;
    }
    if (to_join.joinable()) {
      to_join.join();
    }
  }

  PdfInfoResult GetInfoOnWorker(const std::string& path_utf8) {
    PdfInfoResult out;
    CachedPdfDoc* entry = nullptr;
    std::string err;
    bool encrypted = false;
    if (!EnsureDocOnWorker(path_utf8, &entry, &encrypted, &err)) {
      out.is_encrypted = encrypted;
      out.error = err;
      return out;
    }
    out.ok = true;
    out.page_count = static_cast<int>(entry->pages.size());
    out.pages = entry->pages;
    return out;
  }

  PdfRenderResult RenderPageOnWorker(const std::string& path_utf8,
                                     int page_index,
                                     uint32_t target_width_px) {
    PdfRenderResult out;
    out.page_index = std::max(0, page_index);
    CachedPdfDoc* entry = nullptr;
    std::string err;
    bool encrypted = false;
    if (!EnsureDocOnWorker(path_utf8, &entry, &encrypted, &err)) {
      out.error = err;
      return out;
    }
    UINT32 count = static_cast<UINT32>(entry->pages.size());
    out.page_count = static_cast<int>(count);
    if (count == 0) {
      out.error = "PDF has zero pages";
      return out;
    }
    UINT32 idx = static_cast<UINT32>(
        std::clamp<int>(page_index, 0, static_cast<int>(count) - 1));
    out.page_index = static_cast<int>(idx);

    ComPtr<IPdfPage> page;
    if (FAILED(entry->doc->GetPage(idx, &page)) || !page) {
      out.error = "Failed to get PDF page";
      return out;
    }

    ComPtr<IInspectable> stream_insp;
    HStringHolder stream_cls(
        RuntimeClass_Windows_Storage_Streams_InMemoryRandomAccessStream);
    ComPtr<IRandomAccessStream> ra;
    if (FAILED(::RoActivateInstance(stream_cls.value, &stream_insp)) ||
        FAILED(stream_insp.As(&ra))) {
      out.error = "Failed to allocate render stream";
      return out;
    }

    ComPtr<IInspectable> opt_insp;
    HStringHolder opt_cls(RuntimeClass_Windows_Data_Pdf_PdfPageRenderOptions);
    ComPtr<IPdfPageRenderOptions> opts;
    if (SUCCEEDED(::RoActivateInstance(opt_cls.value, &opt_insp)) &&
        SUCCEEDED(opt_insp.As(&opts))) {
      opts->put_DestinationWidth(
          std::clamp<uint32_t>(target_width_px, 120u, 3600u));
    }

    ComPtr<IAsyncAction> render_op;
    HRESULT hr = opts ? page->RenderWithOptionsToStreamAsync(ra.Get(), opts.Get(),
                                                             &render_op)
                      : page->RenderToStreamAsync(ra.Get(), &render_op);
    if (FAILED(hr) || !render_op) {
      out.error = "Failed to start PDF page render";
      return out;
    }
    auto* rcb =
        new SyncWinRtHandler<IAsyncActionCompletedHandler, IAsyncAction>();
    hr = rcb->WaitOn(render_op.Get(), "pdf-render");
    rcb->Release();
    if (FAILED(hr)) {
      out.error = "PDF page render failed";
      return out;
    }

    UINT64 sz = 0;
    ra->get_Size(&sz);
    if (sz == 0 || sz > 32u * 1024u * 1024u) {
      out.error = "Rendered stream size invalid";
      return out;
    }
    ra->Seek(0);

    ComPtr<IBufferFactory> buf_fac;
    HStringHolder buf_cls(RuntimeClass_Windows_Storage_Streams_Buffer);
    ComPtr<IBuffer> buf;
    ComPtr<IInputStream> in_s;
    if (FAILED(::RoGetActivationFactory(buf_cls.value, IID_PPV_ARGS(&buf_fac))) ||
        FAILED(buf_fac->Create(static_cast<UINT32>(sz), &buf)) ||
        FAILED(ra.As(&in_s))) {
      out.error = "Failed to initialize output buffer";
      return out;
    }

    ComPtr<IAsyncOperationWithProgress<IBuffer*, UINT32>> read_op;
    if (FAILED(in_s->ReadAsync(buf.Get(), static_cast<UINT32>(sz),
                               InputStreamOptions_None, &read_op))) {
      out.error = "Failed to read rendered stream";
      return out;
    }
    auto* rdc = new SyncWinRtHandler<
        IAsyncOperationWithProgressCompletedHandler<IBuffer*, UINT32>,
        IAsyncOperationWithProgress<IBuffer*, UINT32>>();
    hr = rdc->WaitOn(read_op.Get(), "pdf-read");
    rdc->Release();
    ComPtr<IBuffer> filled;
    if (FAILED(hr) || FAILED(read_op->GetResults(&filled)) || !filled) {
      out.error = "Failed to acquire rendered buffer";
      return out;
    }

    ComPtr<IBufByteAccess> acc;
    UINT32 len = 0;
    byte* ptr = nullptr;
    if (FAILED(filled->QueryInterface(kIidBufBytes,
                                      reinterpret_cast<void**>(acc.GetAddressOf()))) ||
        FAILED(filled->get_Length(&len)) || FAILED(acc->Buffer(&ptr)) || !ptr ||
        len == 0) {
      out.error = "Failed to access rendered PNG bytes";
      return out;
    }
    out.png.assign(ptr, ptr + len);
    out.ok = true;
    return out;
  }

  DesktopBackdropResult BuildDesktopBackdropOnWorker(
      const std::wstring& wallpaper_path) {
    DesktopBackdropResult out;
    if (wallpaper_path.empty()) return out;

    ComPtr<IWICImagingFactory> fac;
    if (FAILED(::CoCreateInstance(CLSID_WICImagingFactory, nullptr,
                                  CLSCTX_INPROC_SERVER, IID_PPV_ARGS(&fac))) ||
        !fac) {
      return out;
    }

    ComPtr<IWICBitmapDecoder> decoder;
    if (FAILED(fac->CreateDecoderFromFilename(
            wallpaper_path.c_str(), nullptr, GENERIC_READ,
            WICDecodeMetadataCacheOnDemand, &decoder)) ||
        !decoder) {
      return out;
    }

    ComPtr<IWICBitmapFrameDecode> frame;
    if (FAILED(decoder->GetFrame(0, &frame)) || !frame) return out;

    UINT src_w = 0, src_h = 0;
    if (FAILED(frame->GetSize(&src_w, &src_h)) || src_w == 0 || src_h == 0) {
      return out;
    }

    constexpr UINT kMaxEdge = 192;
    UINT dst_w = src_w, dst_h = src_h;
    if (src_w >= src_h && src_w > kMaxEdge) {
      dst_w = kMaxEdge;
      dst_h = std::max<UINT>(24, static_cast<UINT>(
          (static_cast<uint64_t>(src_h) * kMaxEdge) / src_w));
    } else if (src_h > src_w && src_h > kMaxEdge) {
      dst_h = kMaxEdge;
      dst_w = std::max<UINT>(24, static_cast<UINT>(
          (static_cast<uint64_t>(src_w) * kMaxEdge) / src_h));
    }

    ComPtr<IWICBitmapScaler> scaler;
    if (FAILED(fac->CreateBitmapScaler(&scaler)) ||
        FAILED(scaler->Initialize(frame.Get(), dst_w, dst_h,
                                  WICBitmapInterpolationModeFant))) {
      return out;
    }

    ComPtr<IWICFormatConverter> conv;
    if (FAILED(fac->CreateFormatConverter(&conv)) ||
        FAILED(conv->Initialize(scaler.Get(), GUID_WICPixelFormat32bppBGRA,
                                WICBitmapDitherTypeNone, nullptr, 0.0,
                                WICBitmapPaletteTypeCustom))) {
      return out;
    }

    const UINT stride = dst_w * 4;
    std::vector<uint8_t> pixels(static_cast<size_t>(stride) * dst_h);
    if (FAILED(conv->CopyPixels(nullptr, stride,
                                static_cast<UINT>(pixels.size()),
                                pixels.data()))) {
      return out;
    }

    // Two-pass separable box blur (radius 6 on ~192px image ~= 55px Mica blur on 1080p).
    std::vector<uint8_t> scratch(pixels.size());
    constexpr int kRadius = 6;
    const int iw = static_cast<int>(dst_w);
    const int ih = static_cast<int>(dst_h);
    auto blur_pass = [&]() {
      const int win = kRadius * 2 + 1;
      for (int y = 0; y < ih; ++y) {
        const uint8_t* row = pixels.data() + static_cast<size_t>(y) * stride;
        uint8_t* dst = scratch.data() + static_cast<size_t>(y) * stride;
        int sb = 0, sg = 0, sr = 0;
        for (int dx = -kRadius; dx <= kRadius; ++dx) {
          int cx = std::clamp(dx, 0, iw - 1);
          const uint8_t* p = row + static_cast<size_t>(cx) * 4;
          sb += p[0];
          sg += p[1];
          sr += p[2];
        }
        for (int x = 0; x < iw; ++x) {
          uint8_t* o = dst + static_cast<size_t>(x) * 4;
          o[0] = static_cast<uint8_t>(sb / win);
          o[1] = static_cast<uint8_t>(sg / win);
          o[2] = static_cast<uint8_t>(sr / win);
          o[3] = 255;
          int rem_x = std::clamp(x - kRadius, 0, iw - 1);
          int add_x = std::clamp(x + kRadius + 1, 0, iw - 1);
          const uint8_t* pr = row + static_cast<size_t>(rem_x) * 4;
          const uint8_t* pa = row + static_cast<size_t>(add_x) * 4;
          sb += static_cast<int>(pa[0]) - static_cast<int>(pr[0]);
          sg += static_cast<int>(pa[1]) - static_cast<int>(pr[1]);
          sr += static_cast<int>(pa[2]) - static_cast<int>(pr[2]);
        }
      }
      for (int x = 0; x < iw; ++x) {
        int sb = 0, sg = 0, sr = 0;
        for (int dy = -kRadius; dy <= kRadius; ++dy) {
          int cy = std::clamp(dy, 0, ih - 1);
          const uint8_t* p =
              scratch.data() + static_cast<size_t>(cy) * stride + static_cast<size_t>(x) * 4;
          sb += p[0];
          sg += p[1];
          sr += p[2];
        }
        for (int y = 0; y < ih; ++y) {
          uint8_t* o =
              pixels.data() + static_cast<size_t>(y) * stride + static_cast<size_t>(x) * 4;
          o[0] = static_cast<uint8_t>(sb / win);
          o[1] = static_cast<uint8_t>(sg / win);
          o[2] = static_cast<uint8_t>(sr / win);
          o[3] = 255;
          int rem_y = std::clamp(y - kRadius, 0, ih - 1);
          int add_y = std::clamp(y + kRadius + 1, 0, ih - 1);
          const uint8_t* pr =
              scratch.data() + static_cast<size_t>(rem_y) * stride + static_cast<size_t>(x) * 4;
          const uint8_t* pa =
              scratch.data() + static_cast<size_t>(add_y) * stride + static_cast<size_t>(x) * 4;
          sb += static_cast<int>(pa[0]) - static_cast<int>(pr[0]);
          sg += static_cast<int>(pa[1]) - static_cast<int>(pr[1]);
          sr += static_cast<int>(pa[2]) - static_cast<int>(pr[2]);
        }
      }
    };
    blur_pass();
    blur_pass();

    ComPtr<IStream> mem_stream;
    if (FAILED(::CreateStreamOnHGlobal(nullptr, TRUE, &mem_stream)) ||
        !mem_stream) {
      return out;
    }
    ComPtr<IWICBitmapEncoder> encoder;
    if (FAILED(fac->CreateEncoder(GUID_ContainerFormatPng, nullptr, &encoder)) ||
        FAILED(encoder->Initialize(mem_stream.Get(),
                                   WICBitmapEncoderNoCache))) {
      return out;
    }
    ComPtr<IWICBitmapFrameEncode> enc_frame;
    if (FAILED(encoder->CreateNewFrame(&enc_frame, nullptr)) ||
        FAILED(enc_frame->Initialize(nullptr)) ||
        FAILED(enc_frame->SetSize(dst_w, dst_h))) {
      return out;
    }
    WICPixelFormatGUID pf = GUID_WICPixelFormat32bppBGRA;
    if (FAILED(enc_frame->SetPixelFormat(&pf)) ||
        FAILED(enc_frame->WritePixels(dst_h, stride,
                                      static_cast<UINT>(pixels.size()),
                                      pixels.data())) ||
        FAILED(enc_frame->Commit()) || FAILED(encoder->Commit())) {
      return out;
    }

    HGLOBAL hglobal = nullptr;
    if (FAILED(::GetHGlobalFromStream(mem_stream.Get(), &hglobal)) ||
        !hglobal) {
      return out;
    }
    STATSTG stat{};
    if (FAILED(mem_stream->Stat(&stat, STATFLAG_NONAME)) ||
        stat.cbSize.QuadPart == 0 ||
        stat.cbSize.QuadPart > 4ULL * 1024ULL * 1024ULL) {
      return out;
    }
    const size_t png_len = static_cast<size_t>(stat.cbSize.QuadPart);
    if (const void* raw = ::GlobalLock(hglobal)) {
      const auto* bytes = static_cast<const uint8_t*>(raw);
      out.png.assign(bytes, bytes + png_len);
      ::GlobalUnlock(hglobal);
      out.width = static_cast<int>(dst_w);
      out.height = static_cast<int>(dst_h);
      out.ok = true;
    }
    return out;
  }

 private:
  void RunLoop() {
    const HRESULT ro_hr = ::RoInitialize(RO_INIT_MULTITHREADED);
    bool did_init = SUCCEEDED(ro_hr);
    NativeLog("INFO", "pdf-worker RoInitialize hr=" + std::to_string(static_cast<long>(ro_hr)));
    for (;;) {
      std::function<void()> task;
      {
        std::unique_lock<std::mutex> lk(mu_);
        cv_.wait(lk, [this]() { return stopping_ || !tasks_.empty(); });
        if (stopping_ && tasks_.empty()) break;
        task = std::move(tasks_.front());
        tasks_.pop_front();
      }
      if (task) task();
    }
    cache_.clear();
    if (did_init) ::RoUninitialize();
  }

  bool EnsureDocOnWorker(const std::string& path_utf8,
                         CachedPdfDoc** out_entry,
                         bool* out_encrypted,
                         std::string* out_err) {
    if (out_encrypted) *out_encrypted = false;
    std::wstring wpath = Utf8ToWideStr(path_utf8);
    if (wpath.empty()) {
      if (out_err) *out_err = "PDF path is empty";
      return false;
    }

    uint64_t disk_size = 0, disk_mtime = 0;
    if (StatFileShared(wpath, &disk_size, &disk_mtime)) {
      for (size_t i = 0; i < cache_.size(); ++i) {
        if (cache_[i].path_utf8 == path_utf8 &&
            cache_[i].file_size == disk_size &&
            cache_[i].mtime == disk_mtime) {
          if (i != 0) {
            std::swap(cache_[0], cache_[i]);
          }
          *out_entry = &cache_[0];
          return true;
        }
      }
    }

    std::vector<uint8_t> bytes;
    uint64_t read_size = 0, read_mtime = 0;
    if (!ReadFileSharedToMemory(wpath, &bytes, &read_size, &read_mtime, out_err)) {
      return false;
    }

    ComPtr<IInspectable> stream_insp;
    HStringHolder stream_cls(
        RuntimeClass_Windows_Storage_Streams_InMemoryRandomAccessStream);
    ComPtr<IRandomAccessStream> ra;
    if (FAILED(::RoActivateInstance(stream_cls.value, &stream_insp)) ||
        FAILED(stream_insp.As(&ra))) {
      if (out_err) *out_err = "Failed to allocate PDF memory stream";
      return false;
    }

    ComPtr<IBufferFactory> buf_fac;
    HStringHolder buf_cls(RuntimeClass_Windows_Storage_Streams_Buffer);
    ComPtr<IBuffer> buf;
    if (FAILED(::RoGetActivationFactory(buf_cls.value, IID_PPV_ARGS(&buf_fac))) ||
        FAILED(buf_fac->Create(static_cast<UINT32>(bytes.size()), &buf))) {
      if (out_err) *out_err = "Failed to allocate PDF memory buffer";
      return false;
    }

    ComPtr<IBufByteAccess> acc;
    byte* dst = nullptr;
    if (FAILED(buf->QueryInterface(kIidBufBytes,
                                   reinterpret_cast<void**>(acc.GetAddressOf()))) ||
        FAILED(acc->Buffer(&dst)) || !dst) {
      if (out_err) *out_err = "Failed to write PDF memory buffer";
      return false;
    }
    std::memcpy(dst, bytes.data(), bytes.size());
    buf->put_Length(static_cast<UINT32>(bytes.size()));
    bytes.clear();
    bytes.shrink_to_fit();

    ComPtr<IOutputStream> out_s;
    if (FAILED(ra.As(&out_s))) {
      if (out_err) *out_err = "Failed to cast memory stream output";
      return false;
    }
    ComPtr<IAsyncOperationWithProgress<UINT32, UINT32>> wr_op;
    if (FAILED(out_s->WriteAsync(buf.Get(), &wr_op)) || !wr_op) {
      if (out_err) *out_err = "Failed to write PDF memory stream";
      return false;
    }
    auto* wcb = new SyncWinRtHandler<
        IAsyncOperationWithProgressCompletedHandler<UINT32, UINT32>,
        IAsyncOperationWithProgress<UINT32, UINT32>>();
    HRESULT hr = wcb->WaitOn(wr_op.Get(), "pdf-write-stream");
    wcb->Release();
    if (FAILED(hr)) {
      if (out_err) *out_err = "Timed out writing PDF memory stream";
      return false;
    }
    ra->Seek(0);

    ComPtr<IPdfDocumentStatics> pdf_stat;
    HStringHolder pdf_cls(RuntimeClass_Windows_Data_Pdf_PdfDocument);
    if (FAILED(::RoGetActivationFactory(pdf_cls.value, IID_PPV_ARGS(&pdf_stat)))) {
      if (out_err) *out_err = "Windows.Data.Pdf unavailable";
      return false;
    }
    ComPtr<IAsyncOperation<ABI::Windows::Data::Pdf::PdfDocument*>> pdf_op;
    if (FAILED(pdf_stat->LoadFromStreamAsync(ra.Get(), &pdf_op)) || !pdf_op) {
      if (out_err) *out_err = "Failed to load PDF from memory stream";
      return false;
    }
    auto* pcb = new SyncWinRtHandler<
        IAsyncOperationCompletedHandler<ABI::Windows::Data::Pdf::PdfDocument*>,
        IAsyncOperation<ABI::Windows::Data::Pdf::PdfDocument*>>();
    NativeLog("INFO", "pdf-doc LoadFromStreamAsync issued bytes=" + std::to_string(bytes.size()));
    hr = pcb->WaitOn(pdf_op.Get(), "pdf-load");
    pcb->Release();
    ComPtr<IPdfDocument> doc;
    if (FAILED(hr) || FAILED(pdf_op->GetResults(&doc)) || !doc) {
      if (out_err) *out_err = "Invalid or password-protected PDF";
      return false;
    }

    boolean is_prot = FALSE;
    if (SUCCEEDED(doc->get_IsPasswordProtected(&is_prot)) && is_prot) {
      if (out_encrypted) *out_encrypted = true;
      if (out_err) *out_err = "Password-protected PDF is not supported";
      return false;
    }

    UINT32 count = 0;
    if (FAILED(doc->get_PageCount(&count)) || count == 0) {
      if (out_err) *out_err = "PDF contains no pages";
      return false;
    }

    std::vector<PdfPageSizePt> pages;
    pages.reserve(count);
    for (UINT32 i = 0; i < count; ++i) {
      ComPtr<IPdfPage> page;
      Size sz{595.0f / static_cast<float>(kPointsPerDip),
              842.0f / static_cast<float>(kPointsPerDip)};
      if (SUCCEEDED(doc->GetPage(i, &page)) && page) {
        page->get_Size(&sz);
      }
      pages.push_back(PdfPageSizePt{
          static_cast<double>(sz.Width) * kPointsPerDip,
          static_cast<double>(sz.Height) * kPointsPerDip,
      });
    }

    cache_.erase(
        std::remove_if(cache_.begin(), cache_.end(),
                       [&](const CachedPdfDoc& c) { return c.path_utf8 == path_utf8; }),
        cache_.end());
    if (cache_.size() >= 2) {
      cache_.pop_back();
    }
    CachedPdfDoc next;
    next.path_utf8 = path_utf8;
    next.file_size = read_size;
    next.mtime = read_mtime;
    next.doc = doc;
    next.pages = std::move(pages);
    cache_.insert(cache_.begin(), std::move(next));
    *out_entry = &cache_[0];
    return true;
  }

  std::mutex mu_;
  std::condition_variable cv_;
  std::deque<std::function<void()>> tasks_;
  std::thread worker_;
  bool started_ = false;
  bool stopping_ = false;
  std::vector<CachedPdfDoc> cache_;
};

}  // namespace

void GetPdfInfoAsyncNative(const std::string& path_utf8,
                           std::function<void(PdfInfoResult)> cb) {
  PdfWorker::Instance().Enqueue([path_utf8, cb = std::move(cb)]() {
    auto res = PdfWorker::Instance().GetInfoOnWorker(path_utf8);
    if (cb) cb(std::move(res));
  });
}

void RenderPdfPageAsyncNative(const std::string& path_utf8,
                              int page_index,
                              uint32_t target_width_px,
                              std::function<void(PdfRenderResult)> cb) {
  PdfWorker::Instance().Enqueue([path_utf8, page_index, target_width_px,
                                 cb = std::move(cb)]() {
    auto res = PdfWorker::Instance().RenderPageOnWorker(path_utf8, page_index,
                                                        target_width_px);
    if (cb) cb(std::move(res));
  });
}

void CaptureDesktopBackdropAsyncNative(
    const std::wstring& wallpaper_path,
    std::function<void(DesktopBackdropResult)> cb) {
  PdfWorker::Instance().Enqueue([wallpaper_path, cb = std::move(cb)]() {
    auto res = PdfWorker::Instance().BuildDesktopBackdropOnWorker(wallpaper_path);
    if (cb) cb(std::move(res));
  });
}

void ClosePdfDocCacheNative(const std::string& path_utf8) {
  PdfWorker::Instance().InvalidatePath(path_utf8);
}

void ShutdownPdfWorkerNative() { PdfWorker::Instance().Shutdown(); }
