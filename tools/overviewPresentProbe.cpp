// Observe the overview seek line in composed Windows desktop frames.
// Build from a Visual Studio Developer Command Prompt and pass the executable
// to qualify_overview_latency.py --foreground-probe. Only coordinates leave
// the process. The staging texture covers eleven rows of the waveform lane.
#include <windows.h>
#include <d3d11.h>
#include <dxgi1_2.h>
#include <wrl/client.h>
#include <algorithm>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <stdexcept>

using Microsoft::WRL::ComPtr;

static void check(HRESULT result) {
    if (FAILED(result)) {
        std::fprintf(stderr, "Display probe HRESULT 0x%08lx\n", result);
        throw std::runtime_error("Display probe failed");
    }
}

static int observe(HWND window, int left, int width, int y, const wchar_t* path, unsigned rgb, int tolerance) {
    SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    POINT start{left, y - 5};
    if (!ClientToScreen(window, &start) || width < 1) return 2;
    ComPtr<IDXGIFactory1> factory;
    check(CreateDXGIFactory1(IID_PPV_ARGS(&factory)));
    ComPtr<IDXGIAdapter1> adapter;
    ComPtr<IDXGIOutput> output;
    DXGI_OUTPUT_DESC bounds{};
    bool found = false;
    for (UINT a = 0; !found; ++a) {
        HRESULT hr = factory->EnumAdapters1(a, adapter.ReleaseAndGetAddressOf());
        if (hr == DXGI_ERROR_NOT_FOUND) return 2;
        check(hr);
        for (UINT o = 0; !found; ++o) {
            hr = adapter->EnumOutputs(o, output.ReleaseAndGetAddressOf());
            if (hr == DXGI_ERROR_NOT_FOUND) break;
            check(hr);
            check(output->GetDesc(&bounds));
            found = bounds.AttachedToDesktop && PtInRect(&bounds.DesktopCoordinates, start);
        }
    }
    const RECT& area = bounds.DesktopCoordinates;
    if (start.x + width > area.right || start.y + 11 > area.bottom ||
        bounds.Rotation != DXGI_MODE_ROTATION_IDENTITY) return 2;
    ComPtr<ID3D11Device> device;
    ComPtr<ID3D11DeviceContext> context;
    check(D3D11CreateDevice(adapter.Get(), D3D_DRIVER_TYPE_UNKNOWN, nullptr, 0,
                            nullptr, 0, D3D11_SDK_VERSION, &device, nullptr, &context));
    ComPtr<IDXGIOutput1> output1;
    check(output.As(&output1));
    ComPtr<IDXGIOutputDuplication> duplication;
    check(output1->DuplicateOutput(device.Get(), &duplication));
    D3D11_TEXTURE2D_DESC desc{};
    desc.Width = width;
    desc.Height = 11;
    desc.MipLevels = desc.ArraySize = desc.SampleDesc.Count = 1;
    desc.Format = DXGI_FORMAT_B8G8R8A8_UNORM;
    desc.Usage = D3D11_USAGE_STAGING;
    desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
    ComPtr<ID3D11Texture2D> staging;
    check(device->CreateTexture2D(&desc, nullptr, &staging));
    const UINT x0 = start.x - area.left, y0 = start.y - area.top;
    const D3D11_BOX strip{x0, y0, 0, x0 + desc.Width, y0 + desc.Height, 1};
    FILE* file = nullptr;
    if (_wfopen_s(&file, path, L"w") != 0) return 2;
    std::fputs("qpc,accumulated,foreground,x\n", file);
    std::fflush(file);
    while (IsWindow(window)) {
        DXGI_OUTDUPL_FRAME_INFO frame{};
        ComPtr<IDXGIResource> desktop;
        const HRESULT hr = duplication->AcquireNextFrame(100, &frame, &desktop);
        if (hr == DXGI_ERROR_WAIT_TIMEOUT) continue;
        check(hr);
        const bool active = GetForegroundWindow() == window;
        int first = -1, last = -1;
        if (active && frame.LastPresentTime.QuadPart) {
            ComPtr<ID3D11Texture2D> source;
            check(desktop.As(&source));
            context->CopySubresourceRegion(staging.Get(), 0, 0, 0, 0, source.Get(), 0, &strip);
            D3D11_MAPPED_SUBRESOURCE map{};
            check(context->Map(staging.Get(), 0, D3D11_MAP_READ, 0, &map));
            for (int col = 0; col < width; ++col) {
                bool line = true;
                for (int row : {0, 5, 10}) {
                    const auto* pixel = static_cast<const BYTE*>(map.pData) + row * map.RowPitch + col * 4;
                    line &= std::abs(pixel[2] - int((rgb >> 16) & 255)) < tolerance &&
                            std::abs(pixel[1] - int((rgb >> 8) & 255)) < tolerance &&
                            std::abs(pixel[0] - int(rgb & 255)) < tolerance;
                }
                if (line) {
                    if (first < 0) first = col;
                    last = col;
                }
            }
            context->Unmap(staging.Get(), 0);
        }
        check(duplication->ReleaseFrame());
        if (frame.LastPresentTime.QuadPart) {
            // An ambiguous match cannot identify a pointer position.
            const int x = first >= 0 && last - first <= 3 ? left + first : -1;
            std::fprintf(file, "%lld,%u,%d,%d\n", frame.LastPresentTime.QuadPart,
                         frame.AccumulatedFrames, active, x);
        }
    }
    return std::fclose(file);
}

int wmain(int argc, wchar_t** argv) {
    if (argc != 6 && argc != 7) return 2;
    try {
        return observe(reinterpret_cast<HWND>(_wcstoui64(argv[1], nullptr, 10)),
                       _wtoi(argv[2]), _wtoi(argv[3]), _wtoi(argv[4]), argv[5], argc == 7 ? wcstoul(argv[6], nullptr, 16) : 0xd8ad5c,
                       argc == 7 ? 3 : 14);
    } catch (const std::exception& error) {
        std::fprintf(stderr, "%s\n", error.what());
        return 1;
    }
}
