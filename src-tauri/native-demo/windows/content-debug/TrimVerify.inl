namespace {
namespace trim {
winrt::fire_and_forget Verify() {
    try {
        using namespace winrt::Windows::Storage;
        const winrt::apartment_context ui;
        wchar_t path[1024]{};
        const DWORD n = GetEnvironmentVariableW(L"VPASTE_TRIM_EVIDENCE", path, 1024);
        winrt::check_hresult(n && n < 1024 ? S_OK : E_INVALIDARG);
        auto folder = co_await StorageFolder::GetFolderFromPathAsync(path);
        co_await winrt::resume_after(std::chrono::seconds(2));
        co_await ui;
        auto capture = [folder](const wchar_t *name) {
            FrameworkElement root = window && IsWindowVisible(window) ? body.as<FrameworkElement>() : g_panel.root.as<FrameworkElement>();
            return CaptureNativeViewWithBackdrop(root, folder, name, winrt::Windows::UI::Color{255,243,243,243});
        };
        auto click = [](Button b) {
            std::fprintf(stderr,"invoke %s\n", winrt::to_string(winrt::unbox_value<winrt::hstring>(b.Content())).c_str());
            winrt::check_hresult(b.IsLoaded() && b.IsEnabled() && OwnsNativePointer(b,false,b.XamlRoot().Content()) ? S_OK : E_FAIL);
            Automation::Peers::FrameworkElementAutomationPeer::CreatePeerForElement(b)
                .GetPattern(Automation::Peers::PatternInterface::Invoke).as<Automation::Provider::IInvokeProvider>().Invoke();
        };
        co_await capture(L"main.png");
        click(cards.at(0));
        co_await capture(L"picker.png");
        if (mask == L"310") {
            click(actions.at(1));
            co_await capture(L"restored.png");
        } else {
            click(actions.at(1));
            co_await capture(L"library.png");
            click(choices.at(0));
            co_await capture(L"pin.png");
            click(actions.at(0));
            co_await capture(L"manage.png");
            click(choices.at(2));
            co_await capture(L"disabled.png");
            click(actions.at(2));
            co_await capture(L"back.png");
            Navigate(Key::Enter);
            co_await winrt::resume_after(std::chrono::milliseconds(950));
            co_await ui;
            co_await capture(L"compare.png");
            result.Select(5,3);
            co_await capture(L"selection.png");
            click(tools.at(0));
            co_await winrt::resume_after(std::chrono::milliseconds(800));
            co_await ui;
            co_await capture(L"preview.png");
            winrt::check_hresult(result.Text()==L"HellovPaste" && !save.IsEnabled()?S_OK:E_FAIL);
            click(apply);
            co_await capture(L"applied.png");
            click(undo);
            co_await capture(L"undo.png");
            winrt::check_hresult(result.Text()==L"Hello··vPaste"?S_OK:E_FAIL);
            click(confirm); click(confirm);
            co_await capture(L"copied.png");
            for(int i=0;i<4;++i) {
                ChangeTarget(i%2);
                ShowWindow(targets[i%2],SW_SHOWNOACTIVATE);
                SetActiveWindow(targets[i%2]);
                SetFocus(targets[i%2]);
                winrt::check_hresult(GetFocus()==targets[i%2]?S_OK:E_FAIL);
                SetActiveWindow(window);
                Run(0);
                co_await winrt::resume_after(std::chrono::milliseconds(920));
                co_await ui;
                co_await capture(i==0 ? L"target-a.png" : i==1 ? L"target-b.png" : L"target-ready.png");
                if(i<2) {
                    click(paste); click(paste);
                    co_await winrt::resume_after(std::chrono::milliseconds(300));
                    co_await ui;
                    wchar_t text[80]{};
                    GetWindowTextW(targets[i],text,80);
                    winrt::check_hresult(deliveries==unsigned(i+1) && GetFocus()==targets[i] && std::wstring(text)==L"Hello  vPaste"?S_OK:E_FAIL);
                } else {
                    if(i==2) ChangeTarget(1);
                    else SetActiveWindow(targets[0]);
                    co_await winrt::resume_after(std::chrono::milliseconds(300));
                    co_await ui;
                    winrt::check_hresult(!paste.IsEnabled() && deliveries==2?S_OK:E_FAIL);
                    co_await capture(i==2?L"conflict.png":L"blur.png");
                }
            }
            SetActiveWindow(window);
            Run(0);
            co_await winrt::resume_after(std::chrono::milliseconds(10300));
            co_await ui;
            co_await capture(L"timeout.png");
            winrt::check_hresult(!paste.IsEnabled() && state.Text()==L"已超时" ? S_OK:E_FAIL);
            Run(0);
            co_await winrt::resume_after(std::chrono::milliseconds(950));
            co_await ui;
            click(save); click(save);
            co_await capture(L"saved.png");
            Back(); Back();
            co_await capture(L"refreshed.png");
            click(cards.at(1));
            co_await capture(L"again.png");
            Run(0,true);
            co_await capture(L"pending.png");
            click(cards.at(2));
            co_await capture(L"switched.png");
            winrt::check_hresult(page==Page::Pick && card==2 ? S_OK:E_FAIL);
            Back();
            for (int i : {2,4,5,6,7}) {
                g_panel.history.ScrollIntoView(g_panel.history.Items().GetAt(i));
                co_await winrt::resume_after(std::chrono::milliseconds(600));
                co_await ui;
                click(cards.at(i));
                co_await capture(i==2 ? L"lines.png" : i==4 ? L"rich.png" : i==5 ? L"image.png" : i==6 ? L"file.png" : L"temporary.png");
                if (i==5 || i==6) winrt::check_hresult(choices.empty()?S_OK:E_FAIL);
                else {
                    if (i==2) Navigate(Key::Down);
                    Navigate(Key::Enter);
                    co_await winrt::resume_after(std::chrono::milliseconds(950));
                    co_await ui;
                    co_await capture(i==2 ? L"dedupe.png" : i==4 ? L"rich-result.png" : L"temporary-result.png");
                    winrt::check_hresult(confirm.IsEnabled() && save.IsEnabled()==(i!=7) ? S_OK:E_FAIL);
                    Back();
                }
                Back();
            }
        }
        (void)SendRequest(L"trimVerified");
    } catch (...) {
        std::fprintf(stderr,"verify failed %08x\n",unsigned(winrt::to_hresult()));
        (void)SendRequest(L"trimVerifyFailed");
    }
    SetVisible(false);
}
}
}
