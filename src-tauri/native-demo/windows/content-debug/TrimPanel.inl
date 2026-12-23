// Debug-only XAML island on the existing WinUI STA. Only numeric choices leave this UI.
namespace trim {
using namespace winrt::Microsoft::UI::Xaml;
using namespace winrt::Microsoft::UI::Xaml::Controls;
using Key = winrt::Windows::System::VirtualKey;
using Json = winrt::Windows::Data::Json::JsonObject;
constexpr const wchar_t *names[]{L"去除首尾空格", L"按行去重", L"合并连续空行"};
constexpr const wchar_t *ids[]{L"local.trim", L"example.dedupe", L"example.blanklines"};
constexpr const wchar_t *why[]{L"首尾没有空格", L"没有重复文本行", L"没有连续空行"};
std::wstring title, reason, savedQuery;
unsigned saves{};
enum class Page { Pick, Manage, Pins, Run };
Page page = Page::Pick;
HWND window{};
Hosting::DesktopWindowXamlSource island{nullptr};
StackPanel body{nullptr}, rows{nullptr};
TextBox search{nullptr};
TextBlock state{nullptr}, before{nullptr}, caption{nullptr};
TextBox result{nullptr};
HWND targets[2]{}, frozenTarget{};
int destination{};
unsigned pendingPaste{}, deliveries{};
std::chrono::steady_clock::time_point deadline;
TextBlock leftTitle{nullptr};
Button paste{nullptr}, apply{nullptr}, undo{nullptr}, discard{nullptr};
std::vector<Button> tools;
bool focused() { return GetActiveWindow()==window && IsWindowVisible(window); }

void ChangeTarget(int index) {
    destination = index;
    if (pendingPaste || (window && IsWindowVisible(window))) (void)SendRequest(L"panelBlur");
    pendingPaste = 0;
}

void Deliver(std::wstring const &text) {
    pendingPaste = 0;
    auto valid = [] {
        return frozenTarget == targets[destination] && IsWindow(frozenTarget) &&
            GetWindowThreadProcessId(frozenTarget,nullptr)==GetCurrentThreadId();
    };
    if (focused() && valid() && std::chrono::steady_clock::now()<deadline) {
        ShowWindow(frozenTarget,SW_SHOWNOACTIVATE);
        SetActiveWindow(frozenTarget);
        SetFocus(frozenTarget);
        if (valid() && GetActiveWindow()==frozenTarget && GetFocus()==frozenTarget &&
            SetWindowTextW(frozenTarget,text.c_str())) {
            ++deliveries;
            std::fprintf(stderr,"target %d focused=1 count=%u\n",destination,deliveries);
            state.Text(L"已粘贴到模拟目标");
            return;
        }
    }
    state.Text(L"目标已改变，未粘贴");
}
Button confirm{nullptr}, save{nullptr};
std::vector<Button> cards, actions, choices;
std::wstring mask = L"111", original, fits;
int card{}, tool{}, selected{};
unsigned task{};
bool composing{};

TextBlock Label(std::wstring const &value, double size = 14) {
    TextBlock label;
    label.Text(value);
    label.FontSize(size);
    return label;
}

StackPanel Stack(bool horizontal = false) {
    StackPanel box;
    box.Spacing(10);
    if (horizontal) box.Orientation(Orientation::Horizontal);
    return box;
}

Button Action(std::wstring const &label, std::function<void()> fn) {
    Button button;
    button.Content(winrt::box_value(winrt::hstring(label)));
    button.Click([fn](auto const &, auto const &) { fn(); });
    return button;
}

void Send(const wchar_t *op, int index = 0) {
    (void)SendRequest(op, std::to_wstring(task) + L":" + std::to_wstring(card) + L":" + std::to_wstring(index));
}

void View(Page next);
void Back() {
    pendingPaste=0;
    if (page == Page::Run) Send(L"trimCancel");
    if (page != Page::Pick) View(Page::Pick);
    else {
        ShowWindow(window, SW_HIDE);
        SetActiveWindow(g_panel.window);
        for (auto const &button : cards) {
            if (winrt::unbox_value<int>(button.Tag()) != card) continue;
            button.StartBringIntoView();
            button.Focus(FocusState::Programmatic);
            if (GetEnvironmentVariableW(L"VPASTE_TRIM_EVIDENCE", nullptr, 0))
                std::fprintf(stderr,"return row=%d focused=%d\n",card,button.FocusState()!=FocusState::Unfocused);
            break;
        }
    }
}

void Run(int index, bool slow = false) {
    pendingPaste = 0;
    deadline=std::chrono::steady_clock::now()+std::chrono::seconds(10);
    frozenTarget = targets[destination];
    tool = index;
    ++task;
    View(Page::Run);
    Send(slow ? L"trimDelay" : L"trimRun", tool);
}

void Revise(const wchar_t *op, int index=0) {
    if (std::wstring_view(op)==L"trimPreview") {
        if (index < 3) tool=index; // Preview-only actions keep the original rerun target.
        deadline=std::chrono::steady_clock::now()+std::chrono::seconds(10);
    }
    int length = result.SelectionLength();
    int start = length ? result.SelectionStart() : 0;
    auto parent = task++;
    (void)SendRequest(op, std::to_wstring(task)+L":"+std::to_wstring(card)+L":"+std::to_wstring(index)+L":"+
        std::to_wstring(parent)+L":"+std::to_wstring(start)+L":"+std::to_wstring(length));
    View(Page::Run);
}

void Filter() {
    rows.Children().Clear();
    choices.clear();
    selected = 0;
    std::wstring query(search.Text());
    for (auto &c : query) c = static_cast<wchar_t>(towlower(c));
    for (int rank = 0; rank < 4; ++rank) for (int i = 0; i < 3; ++i) {
        const bool pinned = mask[i] >= L'2', enabled = (mask[i] & 1) != 0;
        const bool ok = enabled && fits[i] == L'1';
        if ((ok ? 0 : 2) + (pinned ? 0 : 1) != rank) continue;
        std::wstring title = std::wstring(names[i]) + L"     " + ids[i];
        if (title.find(query) == std::wstring::npos) continue;
        if (pinned) title = L"★   " + title;
        if (page == Page::Pick) title += ok ? L"       运行  →" : std::wstring(L"       ") + (enabled ? (reason.empty() ? why[i] : reason.c_str()) : L"已停用");
        else if (page == Page::Manage) title += enabled ? L"       已启用   ·   停用" : L"       已停用   ·   启用";
        else title += pinned ? L"       取消固定" : L"       固定到顶部";
        auto button = Action(title, [i, view = page, source = card] {
            if (view != page || source != card || !IsWindowVisible(window)) return;
            if (page == Page::Pick) Run(i);
            else Send(page == Page::Pins ? L"trimPin" : L"trimToggle", i);
        });
        button.HorizontalAlignment(HorizontalAlignment::Stretch);
        button.HorizontalContentAlignment(HorizontalAlignment::Left);
        button.Height(52);
        button.IsEnabled(page != Page::Pick || ok);
        if (button.IsEnabled()) {
            if (choices.empty()) button.Background(Brush(211, 234, 255));
            choices.push_back(button);
        }
        rows.Children().Append(button);
    }
    if (!rows.Children().Size()) rows.Children().Append(Label(L"没有匹配的脚本，试试其他关键词。"));
}

void Navigate(Key key) {
    if (choices.empty()) return;
    const int count = static_cast<int>(choices.size());
    if (key == Key::Enter) {
        Automation::Peers::FrameworkElementAutomationPeer::CreatePeerForElement(choices.at(selected))
            .GetPattern(Automation::Peers::PatternInterface::Invoke).as<Automation::Provider::IInvokeProvider>().Invoke();
        return;
    }
    choices[selected].Background(Brush(255,255,255));
    selected = (selected + (key == Key::Down ? 1 : count - 1)) % count;
    choices[selected].Background(Brush(211,234,255));
}

void View(Page next) {
    if (page == Page::Pick && search && next != Page::Pick) savedQuery = search.Text();
    page = next;
    body.Children().Clear();
    actions.clear();
    choices.clear();
    composing = false;
    auto nav = Stack(true);
    auto add = [&](const wchar_t *text, std::function<void()> fn) {
        auto b = Action(text,[fn,g=task,view=page] {
            if (view==page && task==g && (view!=Page::Run || focused())) fn();
        });
        actions.push_back(b);
        nav.Children().Append(b);
        return b;
    };
    body.Children().Append(Label(page == Page::Run ? names[tool] : page == Page::Manage ? L"脚本管理" :
        page == Page::Pins ? L"个人工具库" : L"运行脚本", 25));
    body.Children().Append(Label(title + L"    /    本地处理    ·    只读原文    ·    隔离历史"));
    if (page != Page::Run) {
        std::wstring summary(original);
        std::replace(summary.begin(),summary.end(),L'\n',L'↵');
        body.Children().Append(Label(L"输入    " + summary));
        search = TextBox();
        search.PlaceholderText(L"搜索名称或 ID     ↑ ↓ 选择    Enter 执行    Esc 返回");
        if (page == Page::Pick) search.Text(savedQuery);
        search.MaxLength(60);
        search.IsSpellCheckEnabled(false);
        search.IsTextPredictionEnabled(false);
        search.ContextFlyout(nullptr);
        search.AllowDrop(false);
        search.SelectionFlyout(nullptr);
        search.CopyingToClipboard([](auto const &,auto const &e){ e.Handled(true); });
        search.CuttingToClipboard([](auto const &,auto const &e){ e.Handled(true); });
        search.Paste([](auto const &, auto const &a) { a.Handled(true); });
        search.TextCompositionStarted([](auto const &, auto const &) { composing = true; });
        search.TextCompositionEnded([](auto const &, auto const &) { composing = false; });
        search.TextChanged([](auto const &sender, auto const &) { if (sender == search) Filter(); });
        search.PreviewKeyDown([](auto const &, auto const &a) {
            const auto k = a.Key();
            if ((GetKeyState(VK_CONTROL) & 0x8000) || (GetKeyState(VK_SHIFT) & 0x8000 && k == Key::Delete)) {
                a.Handled(true); return;
            }
            if (!composing && (k == Key::Up || k == Key::Down || k == Key::Enter)) {
                a.Handled(true);
                if (k != Key::Enter || !a.KeyStatus().WasKeyDown) Navigate(k);
            }
        });
        body.Children().Append(search);
        rows = Stack();
        body.Children().Append(rows);
        Filter();
        add(L"脚本管理", [] { View(Page::Manage); });
        add(L"个人工具库", [] { View(Page::Pins); });
        add(page == Page::Pick ? L"关闭" : L"返回选择器", Back);
        body.Children().Append(nav);
        body.Children().Append(Label(page == Page::Pick ? L"蓝色为当前选择，灰色条目显示不可用原因。" : L"设置自动保存到当前隔离库。",13));
        search.Focus(FocusState::Programmatic);
    } else {
        state = Label(L"正在处理…",17);
        body.Children().Append(state);
        auto pair = Stack(true);
        for (bool after : {false,true}) {
            auto pane = Stack();
            pane.Width(277);
            pane.Height(168);
            pane.Padding(Thickness{16,12,16,12});
            pane.Background(after ? Brush(218,244,234) : Brush(232,236,243));
            pane.CornerRadius(CornerRadius{10,10,10,10});
            auto heading = Label(after ? L"处理结果" : L"原文");
            if (after) caption = heading; else leftTitle=heading;
            pane.Children().Append(heading);
            if (after) {
                result = TextBox();
                result.IsReadOnly(true);
                result.FontSize(16);
                result.Height(108);
                result.TextWrapping(TextWrapping::Wrap);
                result.ContextFlyout(nullptr);
                result.SelectionFlyout(nullptr);
                result.AllowDrop(false);
                result.CopyingToClipboard([](auto const &,auto const &e){ e.Handled(true); });
                result.Paste([](auto const &,auto const &e){ e.Handled(true); });
                pane.Children().Append(result);
            } else {
                before = Label(original,16);
                before.Margin(Thickness{10,6,10,0});
                before.TextWrapping(TextWrapping::Wrap);
                pane.Children().Append(before);
            }
            pair.Children().Append(pane);
        }
        body.Children().Append(pair);
        body.Children().Append(Label(L"继续处理    选中右侧片段，或不选以处理全文      · 代表空格，↵ 代表换行",13));
        tools.clear();
        for(int i=0;i<3;++i) tools.push_back(add(names[i],[i]{ Revise(L"trimPreview",i); }));
        tools.push_back(add(L"行号",[]{ Revise(L"trimPreview",3); }));
        tools.push_back(add(L"引用",[]{ Revise(L"trimPreview",4); }));
        undo = add(L"撤销",[]{ Revise(L"trimUndo"); });
        body.Children().Append(nav);
        nav=Stack(true);
        apply = add(L"应用预览",[]{ Revise(L"trimApply"); });
        discard = add(L"放弃",[]{ Revise(L"trimDiscard"); });
        confirm = add(L"复制结果",[]{ Send(L"trimConfirm"); });
        paste = add(destination ? L"粘贴到 B" : L"粘贴到 A",[]{
            if (!pendingPaste) { pendingPaste=task; Send(L"trimPaste"); }
        });
        save = add(card ? L"另存为新记录" : L"临时不可存",[]{ Send(L"trimSave"); });
        for (auto b : {apply,confirm}) {
            b.Background(Brush(20,92,84));
            b.Foreground(Brush(255,255,255));
        }
        for(auto const &b:actions) b.IsEnabled(false);
        auto cancel=add(L"取消",[]{ pendingPaste=0; Send(L"trimCancel"); });
        add(L"返回",Back);
        body.Children().Append(nav);
        nav=Stack(true);
        nav.Children().Append(Label(L"复制和粘贴仅模拟   ·   失焦或运行满 10 秒需重跑",12));
        auto debug=Stack(true);
        debug.Visibility(Visibility::Collapsed);
        auto toggle = add(L"调试选项",[debug]{ debug.Visibility(debug.Visibility()==Visibility::Visible ? Visibility::Collapsed : Visibility::Visible); });
        toggle.FontSize(12);
        toggle.Background(Brush(246,248,251));
        body.Children().Append(nav);
        nav=debug;
        add(L"模拟复制 B",[]{ Send(L"trimCopy"); });
        add(L"延迟重跑",[]{ Run(tool,true); });
        body.Children().Append(nav);
        cancel.Focus(FocusState::Programmatic);
    }
}

LRESULT CALLBACK Proc(HWND h, UINT msg, WPARAM w, LPARAM l) {
    if (msg == WM_CLOSE) { if (page != Page::Pick) Back(); Back(); return 0; }
    if (msg == WM_ACTIVATE && LOWORD(w) == WA_INACTIVE) { pendingPaste=0; (void)SendRequest(L"panelBlur"); }
    return DefWindowProcW(h,msg,w,l);
}

void Open(int index, std::wstring text, std::wstring applicable) {
    pendingPaste=0;
    if (page == Page::Run) Send(L"trimCancel");
    savedQuery.clear();
    card = index;
    original = text;
    fits = applicable;
    if (!window) {
        WNDCLASSW wc{};
        wc.lpfnWndProc = Proc;
        wc.hInstance = GetModuleHandleW(nullptr);
        wc.lpszClassName = L"VPasteSyntheticScripts";
        RegisterClassW(&wc);
        const int dpi = static_cast<int>(GetDpiForWindow(g_panel.window));
        window = CreateWindowExW(WS_EX_TOOLWINDOW,wc.lpszClassName,L"vPaste   ·   内容脚本",
            WS_CAPTION | WS_SYSMENU,CW_USEDEFAULT,CW_USEDEFAULT,MulDiv(640,dpi,96),MulDiv(570,dpi,96),
            g_panel.window,nullptr,wc.hInstance,nullptr);
        winrt::check_bool(window != nullptr);
        island = Hosting::DesktopWindowXamlSource();
        island.Initialize(winrt::Microsoft::UI::GetWindowIdFromWindow(window));
        body = Stack();
        body.RequestedTheme(ElementTheme::Light);
        body.Background(Brush(246,248,251));
        body.Padding(Thickness{30,18,30,18});
        body.PreviewKeyDown([](auto const &, auto const &a) {
            if (!composing && a.Key() == Key::Escape) { a.Handled(true); Back(); }
        });
        island.Content(body);
        RECT rc{};
        GetClientRect(window,&rc);
        island.SiteBridge().MoveAndResize({0,0,rc.right,rc.bottom});
        island.SiteBridge().Show();
    }
    ShowWindow(window,SW_SHOW);
    SetActiveWindow(window);
    View(Page::Pick);
}

void Mount(Grid const &root) {
    g_panel.header.Visibility(Visibility::Collapsed);
    g_panel.search.IsEnabled(false);
    auto bar = Stack(true);
    bar.Margin(Thickness{28,6,0,0});
    bar.Children().Append(Label(L"vPaste     /     内容脚本      ·      隔离历史    /    选卡运行",18));
    for(int i=0;i<2;++i) {
        targets[i]=CreateWindowExW(WS_EX_TOOLWINDOW,L"STATIC",i?L"B":L"A",
            WS_POPUP|WS_BORDER|SS_LEFT,20+i*330,20,310,150,g_panel.window,nullptr,GetModuleHandleW(nullptr),nullptr);
        winrt::check_bool(targets[i]!=nullptr);
        bar.Children().Append(Action(i?L"目标 B":L"目标 A",[i]{ ChangeTarget(i); }));
    }
    bar.Children().Append(Action(L"关闭体验", [] { SetVisible(false,false); }));
    root.Children().Append(bar);
}

void Attach(Grid const &frame, Border const &surface, Json const &item) {
    surface.IsHitTestVisible(false);
    const int i = static_cast<int>(item.GetNamedNumber(L"id")) - 1;
    if (i < 0) return;
    auto b = Action(std::wstring(item.GetNamedString(L"title")) + L"   ·   运行脚本", [i,item] {
        title = item.GetNamedString(L"title");
        reason = item.GetNamedString(L"reason");
        Open(i,std::wstring(item.GetNamedString(L"original")),std::wstring(item.GetNamedString(L"fits")));
    });
    b.Tag(winrt::box_value(i));
    b.HorizontalAlignment(HorizontalAlignment::Center);
    b.VerticalAlignment(VerticalAlignment::Bottom);
    b.Margin(Thickness{0,0,0,40});
    frame.Children().Append(b);
    cards.push_back(b);
}

void Update(Json const &data) {
    auto count = std::stoul(data.GetNamedString(L"saves").c_str());
    if (count != saves) { saves = count; RequestHistory(); }
    const std::wstring next(data.GetNamedString(L"mask"));
    if (mask != next && next.size() == 3) {
        mask = next;
        if (body && page != Page::Run) Filter();
    }
    if (!body || page != Page::Run || data.GetNamedString(L"task") != std::to_wstring(task)) return;
    state.Text(data.GetNamedString(L"state"));
    const auto draft = data.GetNamedObject(L"draft");
    const std::wstring output(draft.GetNamedString(L"text"));
    const bool preview = draft.GetNamedValue(L"base").ValueType()==winrt::Windows::Data::Json::JsonValueType::String;
    auto display=[](std::wstring text) {
        std::replace(text.begin(),text.end(),L' ',L'·');
        std::replace(text.begin(),text.end(),L'\n',L'↵');
        return text;
    };
    result.Text(display(output));
    before.Text(preview ? display(std::wstring(draft.GetNamedString(L"base"))) : original);
    leftTitle.Text(preview ? L"应用前" : L"原文");
    const bool ready=data.GetNamedBoolean(L"ready");
    caption.Text(preview ? L"预览 · 尚未应用" : ready && output.empty() ? L"处理结果 · 空文本" : L"处理结果");
    for(int i=0;i<3;++i) tools[i].IsEnabled(ready && !preview && (mask[i]&1));
    tools[3].IsEnabled(ready && !preview && !output.empty());
    tools[4].IsEnabled(ready && !preview && !output.empty());
    undo.IsEnabled(ready && !preview && draft.GetNamedNumber(L"undo")>0);
    for(auto b:{apply,discard}) {
        b.Visibility(preview ? Visibility::Visible : Visibility::Collapsed);
        b.IsEnabled(ready && preview);
    }
    for(auto b:{save,confirm,paste}) {
        b.Visibility(preview ? Visibility::Collapsed : Visibility::Visible);
        b.IsEnabled(ready && !preview && (b!=save || card!=0));
    }
    if (pendingPaste==task && draft.GetNamedNumber(L"paste")==1) Deliver(output);
}

void Clear() {
    cards.clear(); actions.clear(); choices.clear();
    leftTitle=nullptr; tools.clear(); result=nullptr; before=nullptr;
    paste=apply=undo=discard=nullptr;
    for(auto h:targets) if(IsWindow(h)) DestroyWindow(h);
    state = caption = nullptr; confirm = save = nullptr; search = nullptr; rows = body = nullptr;
    if (island) { island.Close(); island = nullptr; }
    if (window) DestroyWindow(std::exchange(window,nullptr));
}
}
