// Build with scripts/test-fullscreen.ps1. Uses only the current primary mode.
#include <windows.h>
#include <d3d11.h>
#include <wrl/client.h>
#include <cstdio>
using Microsoft::WRL::ComPtr;

static void pump() {
    MSG msg;
    while (PeekMessageW(&msg, nullptr, 0, 0, PM_REMOVE)) {
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
}

int main() {
    SetProcessDPIAware();
    const int width = GetSystemMetrics(SM_CXSCREEN), height = GetSystemMetrics(SM_CYSCREEN);
    HWND window = CreateWindowExW(0, L"STATIC", L"Phoenix DXGI fixture", WS_POPUP | WS_VISIBLE,
                                  0, 0, width, height, nullptr, nullptr, GetModuleHandleW(nullptr), nullptr);
    if (!window) return 1;
    DXGI_SWAP_CHAIN_DESC desc{};
    desc.BufferDesc.Width = width;
    desc.BufferDesc.Height = height;
    desc.BufferDesc.Format = DXGI_FORMAT_R8G8B8A8_UNORM;
    desc.SampleDesc.Count = 1;
    desc.BufferUsage = DXGI_USAGE_RENDER_TARGET_OUTPUT;
    desc.BufferCount = 2;
    desc.OutputWindow = window;
    desc.Windowed = TRUE;
    desc.SwapEffect = DXGI_SWAP_EFFECT_DISCARD;
    ComPtr<IDXGISwapChain> swap;
    ComPtr<ID3D11Device> device;
    ComPtr<ID3D11DeviceContext> context;
    HRESULT hr = D3D11CreateDeviceAndSwapChain(nullptr, D3D_DRIVER_TYPE_HARDWARE, nullptr, 0,
        nullptr, 0, D3D11_SDK_VERSION, &desc, &swap, &device, nullptr, &context);
    if (FAILED(hr)) return 2;
    struct Restore {
        IDXGISwapChain* swap;
        ~Restore() { swap->SetFullscreenState(FALSE, nullptr); }
    } restore{swap.Get()};
    for (int phase = 0; phase < 2; ++phase) {
        ShowWindow(window, SW_RESTORE);
        SetForegroundWindow(window);
        // Windows can deny foreground activation to a background test runner.
        // Leave time to focus the fixture manually. Never score a windowed fallback.
        const auto waiting = GetTickCount64();
        if (GetForegroundWindow() != window) {
            fprintf(stderr, "Focus the Phoenix DXGI fixture window to continue.\n");
        }
        while (GetForegroundWindow() != window && GetTickCount64() - waiting < 3000) {
            pump();
            Sleep(20);
        }
        pump();
        hr = swap->SetFullscreenState(TRUE, nullptr);
        BOOL fullscreen = FALSE;
        if (hr != S_OK || FAILED(swap->GetFullscreenState(&fullscreen, nullptr)) || !fullscreen) {
            fprintf(stderr, "Fullscreen request failed: 0x%08lx\n", hr);
            return 3;
        }
        if (FAILED(swap->ResizeBuffers(0, width, height, DXGI_FORMAT_UNKNOWN, 0))) return 4;
        ComPtr<ID3D11Texture2D> back;
        ComPtr<ID3D11RenderTargetView> view;
        if (FAILED(swap->GetBuffer(0, IID_PPV_ARGS(&back))) ||
            FAILED(device->CreateRenderTargetView(back.Get(), nullptr, &view))) return 5;
        fprintf(stderr, "DXGI fullscreen TRUE phase %d, %dx%d\n", phase, width, height);
        const auto begin = GetTickCount64();
        while (GetTickCount64() - begin < 2600) {
            pump();
            if (!IsWindow(window) || GetAsyncKeyState(VK_ESCAPE) < 0) return 6;
            if (FAILED(swap->GetFullscreenState(&fullscreen, nullptr)) || !fullscreen) return 7;
            float level = 0.36f + (GetTickCount64() - begin) * 0.00012f;
            const float color[] = {phase ? 0.f : level, phase ? level : 0.f, 0.f, 1.f};
            context->ClearRenderTargetView(view.Get(), color);
            if (swap->Present(1, 0) != S_OK) return 8;
        }
        if (FAILED(swap->SetFullscreenState(FALSE, nullptr))) return 9;
        ShowWindow(window, SW_MINIMIZE);
        pump();
        if (!phase) {
            const auto paused = GetTickCount64();
            while (GetTickCount64() - paused < 1400) { pump(); Sleep(10); }
        }
    }
    return 0;
}
