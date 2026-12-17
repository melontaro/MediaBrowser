#include <windows.h>
#include <shlobj.h>
#include <wrl.h>
using namespace Microsoft::WRL;

// Veto any shell fallback to permanent deletion, including a disabled bin.
class RecycleOnly final : public RuntimeClass<RuntimeClassFlags<ClassicCom>, IFileOperationProgressSink> {
public:
    HRESULT result = E_ABORT;
    STDMETHODIMP PreDeleteItem(DWORD flags, IShellItem* item) override {
        SFGAOF attrs = 0;
        if (!(flags & TSF_DELETE_RECYCLE_IF_POSSIBLE) ||
            FAILED(item->GetAttributes(SFGAO_FOLDER, &attrs)) || (attrs & SFGAO_FOLDER))
            return E_ABORT;
        return S_OK;
    }
    STDMETHODIMP PostDeleteItem(DWORD, IShellItem*, HRESULT hr, IShellItem* recycled) override {
        result = FAILED(hr) ? hr : (recycled ? S_OK : E_ABORT);
        return S_OK;
    }
    STDMETHODIMP StartOperations() override { return S_OK; }
    STDMETHODIMP FinishOperations(HRESULT) override { return S_OK; }
    STDMETHODIMP PreRenameItem(DWORD,IShellItem*,LPCWSTR) override { return E_ABORT; }
    STDMETHODIMP PostRenameItem(DWORD,IShellItem*,LPCWSTR,HRESULT,IShellItem*) override { return S_OK; }
    STDMETHODIMP PreMoveItem(DWORD,IShellItem*,IShellItem*,LPCWSTR) override { return E_ABORT; }
    STDMETHODIMP PostMoveItem(DWORD,IShellItem*,IShellItem*,LPCWSTR,HRESULT,IShellItem*) override { return S_OK; }
    STDMETHODIMP PreCopyItem(DWORD,IShellItem*,IShellItem*,LPCWSTR) override { return E_ABORT; }
    STDMETHODIMP PostCopyItem(DWORD,IShellItem*,IShellItem*,LPCWSTR,HRESULT,IShellItem*) override { return S_OK; }
    STDMETHODIMP PreNewItem(DWORD,IShellItem*,LPCWSTR) override { return E_ABORT; }
    STDMETHODIMP PostNewItem(DWORD,IShellItem*,LPCWSTR,LPCWSTR,DWORD,HRESULT,IShellItem*) override { return S_OK; }
    STDMETHODIMP UpdateProgress(UINT,UINT) override { return S_OK; }
    STDMETHODIMP ResetTimer() override { return S_OK; }
    STDMETHODIMP PauseTimer() override { return S_OK; }
    STDMETHODIMP ResumeTimer() override { return S_OK; }
};

extern "C" HRESULT mb_recycle(const wchar_t* path) {
    HRESULT hr = CoInitializeEx(nullptr, COINIT_APARTMENTTHREADED);
    if (FAILED(hr)) return hr;
    struct Cleanup { ~Cleanup() { CoUninitialize(); } } cleanup;
    ComPtr<IFileOperation> op;
    ComPtr<IShellItem> item;
    auto sink = Make<RecycleOnly>();
    if (!sink) return E_OUTOFMEMORY;
    hr = CoCreateInstance(__uuidof(FileOperation), nullptr, CLSCTX_INPROC_SERVER, IID_PPV_ARGS(&op));
    if (SUCCEEDED(hr)) hr = SHCreateItemFromParsingName(path, nullptr, IID_PPV_ARGS(&item));
    if (SUCCEEDED(hr)) hr = op->SetOperationFlags(FOFX_RECYCLEONDELETE | FOFX_EARLYFAILURE | FOF_NO_UI | FOF_NO_CONNECTED_ELEMENTS);
    if (SUCCEEDED(hr)) hr = op->DeleteItem(item.Get(), sink.Get());
    if (SUCCEEDED(hr)) hr = op->PerformOperations();
    return FAILED(hr) ? hr : sink->result;
}
