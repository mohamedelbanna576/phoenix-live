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

#include <cmath>
// A deterministic time trial for fullscreen capture benchmarks.
// Only runs when the fixture is invoked with --race. No input or game hooks.
#include <d3dcompiler.h>
#include <chrono>
#include <vector>
#include <cstring>
#pragma comment(lib, "d3dcompiler.lib")

static int race(ID3D11Device* device, ID3D11DeviceContext* ctx, IDXGISwapChain* swap,
                ID3D11RenderTargetView* view, HWND window, int width, int height, int seconds) {
    if (width != 1920 || height != 1080 || seconds < 5 || seconds > 10800) return 10;
    const char* shader = R"(
        cbuffer Clock : register(b0) { float t; float x; float2 size; }
        float4 vs(uint i: SV_VertexID): SV_Position {
            return float4(i == 1 ? 3 : -1, i == 2 ? -3 : 1, 0, 1);
        }
        float4 scene(float4 p) {
            float2 uv = p.xy / size;
            float2 q = (uv - .5) * float2(1.77778,1);
            float3 c = lerp(float3(.04,.04,.18), float3(.96,.29,.23), saturate(uv.y*2.15));
            float d = length(q - float2(.34,-.17));
            if (d < .11 && frac(q.y*60) < .84) c = float3(1,.88,.46);
            float horizon = .46 - .08*abs(sin(uv.x*11+t*.25)+.42*sin(uv.x*37+t*.71));
            if (uv.y > horizon) c = float3(.12,.06,.22);
            if (uv.y > .46) {
                float z = .36 / (uv.y - .46);
                float lateral = q.x*z + .4*sin(z*.65+t*1.65);
                float distance = z + t*5;
                c = lerp(float3(.06,.08,.14),float3(.17,.04,.21),saturate(abs(lateral)-.7));
                float mark = abs(frac(distance*2)-.5);
                if (abs(lateral) > .68 && abs(lateral) < .74)
                    c = mark > .25 ? float3(1,.24,.38) : float3(.95,.9,.76);
                if (abs(lateral)<.018 && mark>.25) c = 1;
                if (abs(lateral)>.78 && (abs(frac(lateral*2)-.5)<.035 || mark<.025))
                    c += float3(.25,.08,.51);
                [unroll] for (int i=0;i<8;i++) {
                    float depth = 1+frac(i*.125-t*.18)*12;
                    float2 car = float2((i%2==0?.35:-.35)-.4*sin(depth*.65+t*1.65),.36);
                    float2 delta = abs((uv-float2(.5,.46))*float2(1.77778,1)*depth-car);
                    if (delta.x<.105 && delta.y<.063)
                        c = delta.y < .025 ? float3(.1,.19,.3) : float3(1,.33,.12);
                }
            }
            float2 car = abs(q - float2(x,.37));
            if (car.x < .119 && car.y < .073)
                c = car.y<.026 ? float3(.04,.14,.25) : float3(.03,.92,.85);
            return float4(c,1);
        }
        // Fixed 4x4 spatial supersampling for a repeatable GPU workload.
        float4 ps(float4 p: SV_Position): SV_Target {
            float4 sum = 0;
            [loop] for (int i = 0; i < 16; ++i) {
                float2 offset = (float2(i%4, i/4) - 1.5) / 4.;
                sum += scene(p + float4(offset,0,0));
            }
            return sum / 16;
        }
    )";
    ComPtr<ID3DBlob> v, p;
    ComPtr<ID3D11VertexShader> vs;
    ComPtr<ID3D11PixelShader> ps;
    ComPtr<ID3D11Buffer> clock;
    D3D11_BUFFER_DESC desc{};
    desc.ByteWidth = 16;
    desc.Usage = D3D11_USAGE_DEFAULT;
    desc.BindFlags = D3D11_BIND_CONSTANT_BUFFER;
    if (FAILED(D3DCompile(shader, strlen(shader), nullptr, nullptr, nullptr, "vs", "vs_5_0", 0, 0, &v, nullptr)) ||
        FAILED(D3DCompile(shader, strlen(shader), nullptr, nullptr, nullptr, "ps", "ps_5_0", 0, 0, &p, nullptr)) ||
        FAILED(device->CreateVertexShader(v->GetBufferPointer(), v->GetBufferSize(), nullptr, &vs)) ||
        FAILED(device->CreatePixelShader(p->GetBufferPointer(), p->GetBufferSize(), nullptr, &ps)) ||
        FAILED(device->CreateBuffer(&desc, nullptr, &clock))) return 11;
    D3D11_VIEWPORT viewport{0,0,float(width),float(height),0,1};
    ctx->RSSetViewports(1, &viewport);
    ctx->OMSetRenderTargets(1, &view, nullptr);
    ctx->IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
    ctx->VSSetShader(vs.Get(), nullptr, 0);
    ctx->PSSetShader(ps.Get(), nullptr, 0);
    ctx->PSSetConstantBuffers(0, 1, clock.GetAddressOf());
    using Timer = std::chrono::steady_clock;
    std::vector<double> intervals;
    puts("READY");
    fflush(stdout);
    auto start = Timer::now(), prev = start;
    while (true) {
        pump();
        BOOL fullscreen = FALSE;
        if (GetAsyncKeyState(VK_ESCAPE) < 0 || GetForegroundWindow() != window ||
            FAILED(swap->GetFullscreenState(&fullscreen,nullptr)) || !fullscreen) return 12;
        float t = std::chrono::duration<float>(prev-start).count();
        if (t >= seconds) break;
        float data[] = {t,-.4f*sinf(.29f+1.65f*t),float(width),float(height)};
        ctx->UpdateSubresource(clock.Get(),0,nullptr,data,0,0);
        ctx->Draw(3,0);
        if (swap->Present(0,0) != S_OK) return 13;
        auto now = Timer::now();
        intervals.push_back(std::chrono::duration<double,std::milli>(now-prev).count());
        prev = now;
    }
    for (double ms : intervals) printf("%.6f\n",ms);
    return 0;
}

int main(int argc, char** argv) {
    SetProcessDPIAware();
    const int width = GetSystemMetrics(SM_CXSCREEN), height = GetSystemMetrics(SM_CYSCREEN);
    HWND window = CreateWindowExW(WS_EX_TOPMOST, L"STATIC", L"Phoenix DXGI fixture", WS_POPUP | WS_VISIBLE,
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
        while (GetForegroundWindow() != window && GetTickCount64() - waiting < 5000) {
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
        if (argc == 3 && strcmp(argv[1], "--race") == 0)
            return race(device.Get(), context.Get(), swap.Get(), view.Get(), window, width, height, atoi(argv[2]));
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
