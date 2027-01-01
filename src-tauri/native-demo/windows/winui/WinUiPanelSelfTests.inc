winrt::Windows::Foundation::IAsyncAction AwaitDockRevealForTest() {
    if (!g_panel.dockRevealTimer) co_return;
    const winrt::apartment_context ui;
    const auto deadline = std::chrono::steady_clock::now() + std::chrono::milliseconds(500);
    while (g_panel.dockRevealTimer && std::chrono::steady_clock::now() < deadline) {
        co_await winrt::resume_after(std::chrono::milliseconds(16));
        co_await ui;
    }
    winrt::check_hresult(g_panel.dockRevealTimer ? HRESULT_FROM_WIN32(ERROR_TIMEOUT) : S_OK);
}

// Optional local render artifacts use synthetic content only. RenderTargetBitmap
// captures XAML, not the desktop compositor's Acrylic or the native frame/shadow.
bool OwnsNativePointer(winrt::Microsoft::UI::Xaml::FrameworkElement const &target, bool edges = false,
    winrt::Microsoft::UI::Xaml::UIElement const &searchRoot = nullptr) {
    using namespace winrt::Microsoft::UI::Xaml;
    const auto w = static_cast<float>(target.ActualWidth()), h = static_cast<float>(target.ActualHeight());
    std::vector<winrt::Windows::Foundation::Point> samples{{w * .25f, h / 2}, {w / 2, h / 2}, {w * .75f, h / 2}};
    if (edges) samples.insert(samples.end(), {{2, 2}, {w - 2, 2}, {2, h - 2}, {w - 2, h - 2}});
    for (const auto &sample : samples) {
        const auto point = target.TransformToVisual(nullptr).TransformPoint(sample);
        const auto hits = Media::VisualTreeHelper::FindElementsInHostCoordinates(point,
            searchRoot ? searchRoot : g_panel.root, false);
        auto hit = hits.First();
        auto element = hit.HasCurrent() ? hit.Current().as<DependencyObject>() : nullptr;
        bool owned = false;
        std::wstring path;
        for (; element; element = Media::VisualTreeHelper::GetParent(element)) {
            path += std::wstring{winrt::get_class_name(element)} + L" / ";
            if (element == target) { owned = true; break; }
        }
        if (!owned) {
            std::fprintf(stderr, "WinUI pointer miss: target=%ls point=%.1f,%.1f path=%ls\n",
                winrt::get_class_name(target).c_str(), point.X, point.Y, path.c_str());
            return false;
        }
    }
    return true;
}

winrt::Microsoft::UI::Xaml::Controls::AnimatedIcon ReadAnimatedIcon(
    winrt::Microsoft::UI::Xaml::Controls::Button const &button) {
    using namespace winrt::Microsoft::UI::Xaml::Controls;
    if (const auto icon = button.Content().try_as<AnimatedIcon>()) return icon;
    return button.Content().as<Grid>().Children().GetAt(0).as<AnimatedIcon>();
}

// 验证卡片图标按钮背景非空、水平三点归属自身，且中心与上下内侧采样点首命中均满足 IsCardAction（防止穿透触发卡片粘贴）。
bool CheckCardActionInnerHits(winrt::Microsoft::UI::Xaml::Controls::Button const &button,
    winrt::Microsoft::UI::Xaml::UIElement const &searchRoot) {
    using namespace winrt::Microsoft::UI::Xaml;
    if (!button) return false;
    const bool hasBackground = button.Background() != nullptr;
    if (!hasBackground) {
        std::fprintf(stderr, "WinUI card action miss: target=%ls has nullptr Background\n",
            winrt::get_class_name(button).c_str());
    }
    const bool horizontalOwned = OwnsNativePointer(button, false, searchRoot);
    const auto w = static_cast<float>(button.ActualWidth());
    const auto h = static_cast<float>(button.ActualHeight());
    if (w <= 0.0f || h <= 0.0f) return false;
    bool verticalOwned = true;
    const std::array<winrt::Windows::Foundation::Point, 3> verticalSamples{{
        {w / 2.0f, h / 2.0f},
        {w / 2.0f, h * 0.25f},
        {w / 2.0f, h * 0.75f},
    }};
    for (const auto &sample : verticalSamples) {
        const auto point = button.TransformToVisual(nullptr).TransformPoint(sample);
        const auto hits = Media::VisualTreeHelper::FindElementsInHostCoordinates(point,
            searchRoot ? searchRoot : g_panel.root, false);
        auto first = hits.First();
        if (!first.HasCurrent()) {
            std::fprintf(stderr, "WinUI card action miss: empty hit list at %.1f,%.1f\n", point.X, point.Y);
            verticalOwned = false;
            break;
        }
        const auto firstHit = first.Current();
        if (!IsCardAction(firstHit)) {
            std::fprintf(stderr, "WinUI card action miss: firstHit=%ls at %.1f,%.1f is not card action\n",
                winrt::get_class_name(firstHit).c_str(), point.X, point.Y);
            verticalOwned = false;
            break;
        }
        bool owned = false;
        for (auto element = firstHit.as<DependencyObject>(); element;
            element = Media::VisualTreeHelper::GetParent(element)) {
            if (element == button) { owned = true; break; }
        }
        if (!owned) {
            std::fprintf(stderr, "WinUI card action miss: firstHit=%ls at %.1f,%.1f not owned by target button\n",
                winrt::get_class_name(firstHit).c_str(), point.X, point.Y);
            verticalOwned = false;
            break;
        }
    }
    return hasBackground && horizontalOwned && verticalOwned;
}

void CheckIconScale(winrt::Microsoft::UI::Xaml::Controls::Button const &button,
                    winrt::Microsoft::UI::Xaml::UIElement const &root,
                    winrt::Microsoft::UI::Xaml::FrameworkElement const &glyph,
                    bool checkCornerEdges = true) {
    using winrt::Microsoft::UI::Composition::Vector3KeyFrameAnimation;
    using vpaste::winui::IconInteraction;
    const auto key = winrt::box_value(vpaste::winui::IconScaleResource);
    winrt::check_hresult(glyph && !glyph.IsHitTestVisible() && OwnsNativePointer(button, checkCornerEdges, root) ? S_OK : E_FAIL);
    vpaste::winui::SetGlyphInteraction(glyph, IconInteraction::PointerOver, true);
    const auto hover = glyph.Resources().Lookup(key).as<Vector3KeyFrameAnimation>();
    vpaste::winui::SetGlyphInteraction(glyph, IconInteraction::Pressed, true);
    const auto press = glyph.Resources().Lookup(key).as<Vector3KeyFrameAnimation>();
    winrt::check_hresult(hover.Target() == L"Scale" && hover.KeyFrameCount() == 3 &&
        hover.Duration() == std::chrono::milliseconds(180) && press.KeyFrameCount() == 2 &&
        press.Duration() == std::chrono::milliseconds(120) &&
        OwnsNativePointer(button, checkCornerEdges, root) && !button.Resources().HasKey(key) ? S_OK : E_FAIL);
    vpaste::winui::SetGlyphInteraction(glyph, IconInteraction::ReleasedOver, true);
    winrt::check_hresult(glyph.Resources().Lookup(key).as<Vector3KeyFrameAnimation>().Duration() ==
        std::chrono::milliseconds(180) ? S_OK : E_FAIL);
    vpaste::winui::SetGlyphInteraction(glyph, IconInteraction::PointerOver, false);
    winrt::check_hresult(!glyph.Resources().HasKey(key) && glyph.Scale().x == 1 && glyph.Scale().y == 1 &&
        OwnsNativePointer(button, checkCornerEdges, root) ? S_OK : E_FAIL);
}

winrt::Windows::Foundation::IAsyncAction AwaitNativeLoaded(
    winrt::Microsoft::UI::Xaml::FrameworkElement element) {
    if (element.IsLoaded()) co_return;
    const winrt::apartment_context ui;
    winrt::handle ready{CreateEventW(nullptr, false, false, nullptr)};
    winrt::check_bool(static_cast<bool>(ready));
    const auto token = element.Loaded([signal = ready.get()](auto const &, auto const &) { SetEvent(signal); });
    const bool loaded = co_await winrt::resume_on_signal(ready.get(), std::chrono::seconds(5));
    co_await ui;
    element.Loaded(token);
    winrt::check_hresult(loaded && element.IsLoaded() ? S_OK : HRESULT_FROM_WIN32(ERROR_TIMEOUT));
}

winrt::Windows::Foundation::IAsyncAction CloseNativeFlyout(
    winrt::Microsoft::UI::Xaml::Controls::Primitives::FlyoutBase popup) {
    if (!popup.IsOpen()) co_return;
    const winrt::apartment_context ui;
    winrt::handle ready{CreateEventW(nullptr, false, false, nullptr)};
    winrt::check_bool(static_cast<bool>(ready));
    const auto token = popup.Closed([signal = ready.get()](auto const &, auto const &) { SetEvent(signal); });
    popup.Hide();
    const bool closed = co_await winrt::resume_on_signal(ready.get(), std::chrono::seconds(5));
    co_await ui; popup.Closed(token);
    winrt::check_hresult(closed ? S_OK : HRESULT_FROM_WIN32(ERROR_TIMEOUT));
}

winrt::Microsoft::UI::Xaml::Controls::Grid CardShortcutGrid(winrt::Microsoft::UI::Xaml::Controls::MenuFlyout const &menu) {
    using namespace winrt::Microsoft::UI::Xaml::Controls;
    const auto items = menu.Items();
    if (!items.Size()) return nullptr;
    return items.GetAt(items.Size() - 1).Tag().try_as<Grid>();
}

winrt::Microsoft::UI::Xaml::Controls::Control FindCardMenuCommand(
    winrt::Microsoft::UI::Xaml::Controls::MenuFlyout const &menu, winrt::hstring const &label) {
    using namespace winrt::Microsoft::UI::Xaml;
    using namespace Controls;
    for (const auto &item : menu.Items()) {
        if (const auto command = item.try_as<MenuFlyoutItem>(); command && command.Text() == label) return command;
        if (const auto branch = item.try_as<MenuFlyoutSubItem>(); branch && branch.Text() == label) return branch;
    }
    if (const auto grid = CardShortcutGrid(menu)) {
        for (const auto &element : grid.Children())
            if (const auto button = element.try_as<Button>();
                button && Automation::AutomationProperties::GetName(button) == label) return button;
    }
    return nullptr;
}

winrt::Microsoft::UI::Xaml::Controls::Grid CardCommandIconHost(winrt::Microsoft::UI::Xaml::Controls::Control const &command) {
    using namespace winrt::Microsoft::UI::Xaml::Controls;
    if (const auto item = command.try_as<MenuFlyoutItem>()) return item.Tag().try_as<Grid>();
    if (const auto branch = command.try_as<MenuFlyoutSubItem>()) return branch.Tag().try_as<Grid>();
    if (const auto button = command.try_as<Button>()) return button.Content().try_as<Grid>();
    return nullptr;
}

winrt::Microsoft::UI::Xaml::Controls::PathIcon CardCommandIconLayer(
    winrt::Microsoft::UI::Xaml::Controls::Control const &command, const wchar_t *layerName) {
    using namespace winrt::Microsoft::UI::Xaml::Controls;
    if (const auto host = CardCommandIconHost(command)) {
        for (const auto &child : host.Children()) {
            if (const auto layer = child.try_as<PathIcon>(); layer && layer.Name() == layerName) return layer;
        }
    }
    return nullptr;
}

winrt::Microsoft::UI::Xaml::Controls::IconElement CardCommandIcon(winrt::Microsoft::UI::Xaml::Controls::Control const &command) {
    using namespace winrt::Microsoft::UI::Xaml::Controls;
    if (const auto base = CardCommandIconLayer(command, L"CardIconBase")) return base;
    if (const auto item = command.try_as<MenuFlyoutItem>()) return item.Icon();
    if (const auto branch = command.try_as<MenuFlyoutSubItem>()) return branch.Icon();
    if (const auto button = command.try_as<Button>()) return button.Content().try_as<IconElement>();
    return nullptr;
}

winrt::Microsoft::UI::Xaml::Controls::MenuFlyoutSubItem CardMenuBranch(
    winrt::Microsoft::UI::Xaml::Controls::MenuFlyout const &menu, winrt::hstring const &label) {
    return FindCardMenuCommand(menu, label).try_as<winrt::Microsoft::UI::Xaml::Controls::MenuFlyoutSubItem>();
}

void ExpandCardMenuBranch(winrt::Microsoft::UI::Xaml::Controls::Control const &command) {
    using namespace winrt::Microsoft::UI::Xaml::Automation;
    Peers::FrameworkElementAutomationPeer::CreatePeerForElement(command)
        .GetPattern(Peers::PatternInterface::ExpandCollapse)
        .as<Provider::IExpandCollapseProvider>().Expand();
}

winrt::Windows::Foundation::IAsyncAction CheckNameEmojiPalette(
    std::vector<std::string> const &requests, std::uint32_t &stage) {
    using namespace winrt::Microsoft::UI::Xaml;
    using namespace winrt::Microsoft::UI::Xaml::Controls;
    stage = 44;
    using namespace vpaste::winui;
    winrt::check_hresult(NameEmojiOptions().size() == 112 &&
        SelectedNameEmoji(L"1️⃣   Work") == L"1️⃣" &&
        ApplyNameEmoji(L"🖼️   Work", L"📌") == L"📌 Work" &&
        ApplyNameEmoji(L"🖼️\u3000\uFEFF Work", L"📌") == L"📌 Work" &&
        ApplyNameEmoji(L"👩‍💻 Notes", L"📌") == L"📌 👩‍💻 Notes" ? S_OK : E_FAIL);
    SetTagManagerActive(true);
    TextBox input; input.MaxLength(20); input.Text(L"1️⃣ Work");
    const LanguageScope language;
    UseLanguage(false);
    auto trigger = NameEmojiButton(input);
    auto popup = trigger.Flyout().as<Flyout>();
    auto content = popup.Content().as<Grid>();
    stage = 4401;
    winrt::check_hresult(content.Children().Size() == 2 && content.RowDefinitions().Size() == 2 ? S_OK : E_FAIL);
    auto options = content.Children().GetAt(0).as<GridView>();
    winrt::check_hresult(options.ItemContainerTransitions().Size() == 0 && Grid::GetRow(options) == 0 ? S_OK : E_FAIL);
    UseLanguage(true); RefreshNameEmojiLanguage(trigger);
    winrt::check_hresult(Automation::AutomationProperties::GetName(options) == L"Name emoji" ? S_OK : E_FAIL);
    UseLanguage(false); RefreshNameEmojiLanguage(trigger);
    // 在隔离 XAML 岛里调用真实表情控件，并通过编辑文本移除表情。
    popup.Content(nullptr);
    StackPanel fixture; fixture.Spacing(8);
    fixture.Children().Append(input); fixture.Children().Append(trigger); fixture.Children().Append(content);
    g_panel.xamlSource.Content(fixture); ResizeIsland();
    stage = 4402;
    co_await AwaitNativeLoaded(input);
    co_await AwaitNativeLoaded(options);
    co_await NextNativeFrame();
    winrt::check_hresult(input.IsLoaded() && options.Items().Size() == 112 &&
        popup.Placement() == Controls::Primitives::FlyoutPlacementMode::TopEdgeAlignedLeft &&
        !popup.ShouldConstrainToRootBounds() ? S_OK : E_FAIL);
    stage = 4403;
    const auto density = options.ItemsPanelRoot().as<ItemsWrapGrid>();
    std::fprintf(stderr, "WinUI emoji layout: width=%.1f cell=%.1fx%.1f gap=%.1f errorShown=%d\n",
        content.Width(), density.ItemWidth(), density.ItemHeight(), content.RowSpacing(),
        content.Children().GetAt(1).as<TextBlock>().Visibility() == Visibility::Visible);
    winrt::check_hresult(density.ItemWidth() == 28 && density.ItemHeight() == 28 &&
        content.RowSpacing() == 0 && content.Children().GetAt(1).as<TextBlock>().Visibility() == Visibility::Collapsed ? S_OK : E_FAIL);
    const auto scroll = FindHistoryChild<ScrollViewer>(options);
    const auto bar = FindHistoryChild<Controls::Primitives::ScrollBar>(scroll);
    stage = 44031;
    winrt::check_hresult(scroll && scroll.ScrollableHeight() > 0 && bar && bar.Orientation() == Orientation::Vertical &&
        bar.ActualWidth() > 0 && VisualStateManager::GoToState(scroll, L"MouseIndicatorFull", false) ? S_OK : E_FAIL);
    const auto rightColumnClear = [&](const FrameworkElement &item) {
        if (!item || !item.IsLoaded()) return false;
        const auto right = item.TransformToVisual(content).TransformPoint({static_cast<float>(item.ActualWidth()), 0}).X;
        const auto barLeft = bar.TransformToVisual(content).TransformPoint({0, 0}).X;
        std::fprintf(stderr, "WinUI emoji right edge: item=%.1f scrollbar=%.1f offset=%.1f scale=%.2f\n",
            right, barLeft, scroll.VerticalOffset(), content.XamlRoot().RasterizationScale());
        return std::abs(right - 224) < 1 && right <= barLeft;
    };
    winrt::check_hresult(rightColumnClear(options.ContainerFromIndex(7).try_as<FrameworkElement>()) ? S_OK : E_FAIL);
    std::fprintf(stderr, "WinUI emoji palette: items=%u firstVisible=%d entranceTransitions=%u\n",
        options.Items().Size(), options.ContainerFromIndex(0) != nullptr, options.ItemContainerTransitions().Size());
    stage = 4404;
    const auto requestCount = requests.size();
    const auto option = options.ContainerFromIndex(3).as<FrameworkElement>();
    winrt::check_hresult(option.ActualWidth() <= 28.5 && option.ActualHeight() <= 28.5 ? S_OK : E_FAIL);
    const auto invokeOption = Automation::Peers::FrameworkElementAutomationPeer::CreatePeerForElement(option)
        .GetPattern(Automation::Peers::PatternInterface::Invoke).as<Automation::Provider::IInvokeProvider>();
    invokeOption.Invoke();
    for (int frame = 0; frame < 30 && input.Text() != L"📌 Work"; ++frame) co_await NextNativeFrame();
    winrt::check_hresult(input.Text() == L"📌 Work" && requests.size() == requestCount ? S_OK : E_FAIL);
    input.Text(L"Work"); co_await NextNativeFrame();
    winrt::check_hresult(Automation::AutomationProperties::GetName(trigger) == L"选择名称表情" &&
        requests.size() == requestCount ? S_OK : E_FAIL);
    stage = 45;
    const std::wstring fullName(20, L'x'); input.Text(fullName);
    invokeOption.Invoke(); co_await NextNativeFrame();
    winrt::check_hresult(input.Text() == fullName &&
        content.Children().GetAt(1).as<TextBlock>().Visibility() == Visibility::Visible ? S_OK : E_FAIL);
    input.IsEnabled(false);
    winrt::check_hresult(!trigger.IsEnabled() && !TryApplyNameEmoji(input, L"📌") && input.Text() == fullName ? S_OK : E_FAIL);
    input.IsEnabled(true); input.Text(L"Keep me");
    fixture.Children().RemoveAt(0);
    co_await NextNativeFrame();
    invokeOption.Invoke(); co_await NextNativeFrame();
    winrt::check_hresult(!input.IsLoaded() && input.Text() == L"Keep me" ? S_OK : E_FAIL);
    stage = 4501;
    options.ScrollIntoView(options.Items().GetAt(111));
    for (int frame = 0; frame < 30 && (!options.ContainerFromIndex(111) || scroll.VerticalOffset() <= 0); ++frame)
        co_await NextNativeFrame();
    winrt::check_hresult(scroll.VerticalOffset() > 0 &&
        rightColumnClear(options.ContainerFromIndex(111).try_as<FrameworkElement>()) ? S_OK : E_FAIL);
    SetTagManagerActive(false);
    stage = 46;
}

winrt::Windows::Foundation::IAsyncAction AwaitHistoryOffset(double offset) {
    const winrt::apartment_context ui;
    // Reparenting/replacing items must reach a rendered layout before reading
    // its scroller or range; a matching pre-layout offset is not readiness.
    co_await NextNativeFrame();
    BindHistoryScroll();
    const auto scroll = g_panel.historyScroll;
    const auto target = vpaste::winui::ClampHistoryOffset(offset, scroll.ScrollableWidth());
    if (!g_historyView.restore && std::abs(scroll.HorizontalOffset() - target) <= 0.5) co_return;
    winrt::handle ready{CreateEventW(nullptr, false, false, nullptr)};
    winrt::check_bool(static_cast<bool>(ready));
    const auto token = winrt::Microsoft::UI::Xaml::Media::CompositionTarget::Rendering([signal = ready.get(), target, scroll](auto const &, auto const &) {
        if (!g_historyView.restore && std::abs(scroll.HorizontalOffset() - target) <= 0.5)
            SetEvent(signal);
    });
    const bool reached = co_await winrt::resume_on_signal(ready.get(), std::chrono::seconds(5));
    co_await ui;
    winrt::Microsoft::UI::Xaml::Media::CompositionTarget::Rendering(token);
    if (!reached) std::fprintf(stderr, "WinUI viewport wait: input=%.1f target=%.1f old=%.1f current=%.1f max=%.1f loaded=%d same=%d pending=%d loading=%d\n",
        offset, target, scroll.HorizontalOffset(), g_panel.historyScroll.HorizontalOffset(),
        g_panel.historyScroll.ScrollableWidth(), g_panel.history.IsLoaded(), scroll == g_panel.historyScroll,
        g_historyView.restore.has_value(), g_historyLoading);
    winrt::check_hresult(reached ? S_OK : HRESULT_FROM_WIN32(ERROR_TIMEOUT));
}

winrt::Windows::Foundation::IAsyncAction AwaitCardDetailState(
    std::wstring hash, std::uint64_t request, CardDetailState expected) {
    const winrt::apartment_context ui;
    co_await NextNativeFrame();
    const auto matches = [&] {
        const auto row = FindCard(hash);
        return row && row->cardRequestId == request && row->detailState == expected;
    };
    if (matches()) co_return;
    winrt::handle ready{CreateEventW(nullptr, false, false, nullptr)};
    winrt::check_bool(static_cast<bool>(ready));
    const auto token = winrt::Microsoft::UI::Xaml::Media::CompositionTarget::Rendering(
        [signal = ready.get(), &matches](auto const &, auto const &) { if (matches()) SetEvent(signal); });
    const bool reached = co_await winrt::resume_on_signal(ready.get(), std::chrono::seconds(5));
    co_await ui;
    winrt::Microsoft::UI::Xaml::Media::CompositionTarget::Rendering(token);
    if (!reached) std::fprintf(stderr, "WinUI card detail wait: expected=%d actual=%d bitmap=%d\n", static_cast<int>(expected),
        FindCard(hash) ? static_cast<int>(FindCard(hash)->detailState) : -1,
        FindCard(hash) && static_cast<bool>(FindCard(hash)->pendingBitmap));
    winrt::check_hresult(reached ? S_OK : HRESULT_FROM_WIN32(ERROR_TIMEOUT));
}

winrt::Windows::Foundation::IAsyncAction CaptureNativeViewWithBackdrop(
    winrt::Microsoft::UI::Xaml::FrameworkElement view,
    winrt::Windows::Storage::StorageFolder folder, winrt::hstring name,
    std::optional<winrt::Windows::UI::Color> backdropColor) {
    using namespace winrt::Windows::Graphics::Imaging;
    using namespace winrt::Windows::Storage;
    using namespace winrt::Windows::Storage::Streams;
    const winrt::apartment_context ui;
    view.UpdateLayout();
    co_await NextNativeFrame();
    view.UpdateLayout();
    co_await NextNativeFrame();
    // Native entrance transitions are owned by WinUI. Wait off-thread for their
    // settled state rather than changing system animation settings for a capture.
    co_await winrt::resume_after(std::chrono::milliseconds(400));
    co_await ui;
    view.UpdateLayout();
    RECT client{};
    const auto host = g_panel.queueView && view == g_panel.queueView->Root() && g_panel.queueWindow
        ? g_panel.queueWindow->Handle() : g_panel.window;
    GetClientRect(host, &client);
    std::fprintf(stderr, "WinUI render %ls: root=%.0fx%.0f client=%ldx%ld dpi=%u queue=%d tags=%d\n",
        name.c_str(), view.ActualWidth(), view.ActualHeight(), client.right, client.bottom,
        GetDpiForWindow(host), g_queueViewActive, g_panel.tagManagerViewActive);
    winrt::Microsoft::UI::Xaml::Media::Imaging::RenderTargetBitmap bitmap;
    co_await bitmap.RenderAsync(view);
    const auto pixels = co_await bitmap.GetPixelsAsync();
    std::vector<std::uint8_t> bytes(pixels.Length());
    DataReader::FromBuffer(pixels).ReadBytes(bytes);
    if (backdropColor) {
        // 将半透明 Acrylic 弹窗（Premultiplied BGRA）合到指定的浅/深主题底色上，保证截图在任意查看器下清晰可读。
        const auto bg = *backdropColor;
        for (std::size_t i = 0; i + 3 < bytes.size(); i += 4) {
            const std::uint32_t invAlpha = 255u - bytes[i + 3];
            bytes[i + 0] = static_cast<std::uint8_t>(std::min<std::uint32_t>(255u, bytes[i + 0] + (bg.B * invAlpha) / 255u));
            bytes[i + 1] = static_cast<std::uint8_t>(std::min<std::uint32_t>(255u, bytes[i + 1] + (bg.G * invAlpha) / 255u));
            bytes[i + 2] = static_cast<std::uint8_t>(std::min<std::uint32_t>(255u, bytes[i + 2] + (bg.R * invAlpha) / 255u));
            bytes[i + 3] = 255u;
        }
    }
    const auto file = co_await folder.CreateFileAsync(name, CreationCollisionOption::ReplaceExisting);
    const auto stream = co_await file.OpenAsync(FileAccessMode::ReadWrite);
    const auto encoder = co_await BitmapEncoder::CreateAsync(BitmapEncoder::PngEncoderId(), stream);
    encoder.SetPixelData(BitmapPixelFormat::Bgra8, BitmapAlphaMode::Premultiplied,
        bitmap.PixelWidth(), bitmap.PixelHeight(), 96, 96, bytes);
    co_await encoder.FlushAsync();
}

winrt::Windows::Foundation::IAsyncAction CaptureNativeView(
    winrt::Microsoft::UI::Xaml::FrameworkElement view,
    winrt::Windows::Storage::StorageFolder folder, winrt::hstring name) {
    co_await CaptureNativeViewWithBackdrop(view, folder, name, std::nullopt);
}

// Local regression test only: exercise the real controls with synthetic records.
// The Rust test initializes the shell without an AppHandle or clipboard service.
winrt::fire_and_forget RunNativePresentationRegression(
    std::shared_ptr<std::promise<std::pair<HRESULT, std::uint32_t>>> completion, std::string fileFixtures) {
        std::uint32_t currentStage = 1;
        try {
            co_await AwaitDockRevealForTest();
            ApplyResponse(R"({"id":100,"op":"query","data":{"items":[{"hash":"test-a","itemType":"Text","previewText":"Synthetic history","tags":[]}],"hasMore":false}})");
            winrt::check_hresult(g_panel.history.Items().Size() == 1 ? S_OK : E_FAIL);
            currentStage = 2;
            g_panel.history.SelectedIndex(0);
            ToggleQueueSelectionMode();
            winrt::check_hresult(g_panel.history.SelectionMode() ==
                winrt::Microsoft::UI::Xaml::Controls::ListViewSelectionMode::Multiple ? S_OK : E_FAIL);
            g_panel.history.SelectedItems().Append(g_panel.history.Items().GetAt(0));
            winrt::check_hresult(g_queueSelectedHashes.size() == 1 ? S_OK : E_FAIL);
            currentStage = 3;
            ToggleQueueSelectionMode();
            ApplyResponse(R"({"id":101,"op":"query","data":{"items":[{"hash":"test-b","itemType":"Text","previewText":"New capture","tags":[]}],"hasMore":false}})");
            winrt::check_hresult(g_hashes.size() == 1 && g_hashes[0] == L"test-b" ? S_OK : E_FAIL);
            currentStage = 4;
            const auto dockContent = g_panel.xamlSource.Content();
            RECT dockBeforeQueue{}; GetWindowRect(g_panel.window, &dockBeforeQueue);
            SetQueueViewActive(true);
            RECT dockWithQueue{}; GetWindowRect(g_panel.window, &dockWithQueue);
            winrt::check_hresult(g_panel.xamlSource.Content() == dockContent &&
                EqualRect(&dockBeforeQueue, &dockWithQueue) ? S_OK : E_FAIL);
            g_panel.status.Text(L"No response error");
            ApplyResponse(R"({"id":0,"op":"queueStateUpdate","data":{"active":true,"busy":false,"capacity":100,"revision":1,"items":[{"hash":"test-b","itemType":"Text","previewContent":"New capture","appSource":"Test"}],"error":null,"undoHash":null}})");
            winrt::check_hresult(g_panel.status.Text() == L"No response error" ? S_OK : E_FAIL);
            auto queueRoot = g_panel.queueView->Root().as<winrt::Microsoft::UI::Xaml::Controls::Grid>();
            auto list = queueRoot.Children().GetAt(1).as<winrt::Microsoft::UI::Xaml::Controls::ScrollViewer>();
            auto rows = list.Content().as<winrt::Microsoft::UI::Xaml::Controls::StackPanel>();
            auto heading = queueRoot.Children().GetAt(0)
                .as<winrt::Microsoft::UI::Xaml::Controls::Grid>().Children().GetAt(0)
                .as<winrt::Microsoft::UI::Xaml::Controls::StackPanel>();
            winrt::check_hresult(rows.Children().Size() == 1 ? S_OK : E_FAIL);
            winrt::check_hresult(heading.Children().GetAt(1)
                .as<winrt::Microsoft::UI::Xaml::Controls::TextBlock>().Text() == L"1 / 100" ? S_OK : E_FAIL);
            currentStage = 5;
            {
                const vpaste::winui::LanguageScope language;
                vpaste::winui::UseLanguage(true);
                g_panel.queueView->RefreshLanguage();
            }
            g_panel.queueView->SetTheme(winrt::Microsoft::UI::Xaml::ElementTheme::Dark);
            g_panel.queueView->SetError(L"Synthetic error");
            ApplyResponse(R"({"id":0,"op":"queueStateUpdate","data":{"active":true,"busy":false,"capacity":100,"revision":2,"items":[{"hash":"test-b","itemType":"Text","previewContent":"New capture","appSource":"Test"},{"hash":"test-c","itemType":"Text","previewContent":"Another capture","appSource":"Test"}],"error":null,"undoHash":"test-undo"}})");
            winrt::check_hresult(g_panel.status.Text() == L"No response error" ? S_OK : E_FAIL);
            winrt::check_hresult(rows.Children().Size() == 2 ? S_OK : E_FAIL);
            winrt::check_hresult(heading.Children().GetAt(1)
                .as<winrt::Microsoft::UI::Xaml::Controls::TextBlock>().Text() == L"2 / 100" ? S_OK : E_FAIL);
            currentStage = 6;
            SetQueueViewActive(false);
            SetQueueViewActive(true);
            SetQueueViewActive(false);
            currentStage = 7;
            SetTagManagerActive(true);
            g_panel.tagManager->SetTags(winrt::Windows::Data::Json::JsonArray::Parse(
                LR"([{"id":1,"name":"工作"},{"id":2,"name":"Notes"}])"));
            auto tagRoot = g_panel.tagManager->Root()
                .as<winrt::Microsoft::UI::Xaml::Controls::Grid>();
            const auto tagGroup = tagRoot.Children().GetAt(2)
                .as<winrt::Microsoft::UI::Xaml::Controls::Border>();
            auto tagList = tagGroup.Child().as<winrt::Microsoft::UI::Xaml::Controls::ScrollViewer>();
            auto tagRows = tagList.Content()
                .as<winrt::Microsoft::UI::Xaml::Controls::StackPanel>();
            winrt::check_hresult(tagGroup.CornerRadius() == vpaste::winui::UniformRadius(8) &&
                tagGroup.BorderThickness() == vpaste::winui::UniformThickness(1) &&
                tagRows.Children().Size() == 2 ? S_OK : E_FAIL);
            const auto tagNameAt = [&](std::uint32_t index) {
                return tagRows.Children().GetAt(index)
                    .as<winrt::Microsoft::UI::Xaml::Controls::Border>().Child()
                    .as<winrt::Microsoft::UI::Xaml::Controls::Grid>().Children().GetAt(0)
                    .as<winrt::Microsoft::UI::Xaml::Controls::TextBlock>().Text();
            };
            winrt::check_hresult(tagNameAt(0) == L"工作" ? S_OK : E_FAIL);
            currentStage = 8;
            g_panel.tagManager->SetTags(winrt::Windows::Data::Json::JsonArray::Parse(
                LR"([{"id":1,"name":"工作"},{"id":2,"name":"Notes"},{"id":3,"name":"Personal"}])"));
            winrt::check_hresult(tagRows.Children().Size() == 3 ? S_OK : E_FAIL);
            g_panel.tagManager->SetTags(winrt::Windows::Data::Json::JsonArray::Parse(
                LR"([{"id":1,"name":"Projects"},{"id":3,"name":"Personal"}])"));
            winrt::check_hresult(tagRows.Children().Size() == 2 ? S_OK : E_FAIL);
            winrt::check_hresult(tagNameAt(0) == L"Projects" ? S_OK : E_FAIL);
            currentStage = 9;
            {
                const vpaste::winui::LanguageScope language;
                vpaste::winui::UseLanguage(true);
                g_panel.tagManager->RefreshLanguage();
            }
            g_panel.tagManager->SetTheme(winrt::Microsoft::UI::Xaml::ElementTheme::Dark);
            g_panel.tagManager->SetError(L"Synthetic tag save failure");
            winrt::check_hresult(tagRows.Children().Size() == 2 ? S_OK : E_FAIL);
            SetTagManagerActive(false);
            SetTagManagerActive(true);
            g_panel.tagManager->SetTags(winrt::Windows::Data::Json::JsonArray::Parse(L"[]"));
            winrt::check_hresult(tagRows.Children().Size() == 0 &&
                tagRoot.Children().GetAt(5).as<winrt::Microsoft::UI::Xaml::Controls::StackPanel>()
                    .Children().GetAt(1).as<winrt::Microsoft::UI::Xaml::Controls::TextBlock>().Text() == L"还没有标签"
                ? S_OK : E_FAIL);
            SetTagManagerActive(false);
            currentStage = 10;
            g_panel.history.SelectedIndex(-1);
            ApplyResponse(R"({"id":300,"op":"query","data":{"items":[{"hash":"test-a"},{"hash":"test-b"}]}})");
            // 卡片右键菜单按需懒创建：渲染后默认不提前构造，首次请求时才创建且不与 ContextFlyout 混用。
            winrt::check_hresult(!g_panel.rows[0].contextMenu && !g_panel.rows[0].surface.ContextFlyout() ? S_OK : E_FAIL);
            const auto firstCardMenu = EnsureCardContextMenu(g_panel.rows[0], g_hashes[0]);
            winrt::check_hresult(!g_panel.rows[0].surface.ContextFlyout() &&
                !firstCardMenu.AreOpenCloseAnimationsEnabled() && !firstCardMenu.ShouldConstrainToRootBounds() &&
                firstCardMenu.Placement() == winrt::Microsoft::UI::Xaml::Controls::Primitives::FlyoutPlacementMode::TopEdgeAlignedLeft ? S_OK : E_FAIL);
            winrt::check_hresult(g_selectedHash == L"test-a" &&
                winrt::Microsoft::UI::Xaml::Automation::AutomationProperties::GetName(CardShortcutGrid(firstCardMenu).Children().GetAt(0)) ==
                    Text(L"Copy and paste") &&
                FindCardMenuCommand(firstCardMenu, Text(L"Edit text")) ? S_OK : E_FAIL);
            g_panel.history.SelectedIndex(1);
            ApplyResponse(R"({"id":301,"op":"query","data":{"items":[{"hash":"test-c"},{"hash":"test-a"},{"hash":"test-b"}]}})");
            winrt::check_hresult(g_selectedHash == L"test-b" && g_panel.history.SelectedIndex() == 2 ? S_OK : E_FAIL);
            ApplyResponse(R"({"id":302,"op":"query","data":{"items":[{"hash":"test-a"}]}})");
            winrt::check_hresult(g_selectedHash == L"test-a" ? S_OK : E_FAIL);
            ApplyResponse(R"({"id":303,"op":"query","data":{"items":[]}})");
            winrt::check_hresult(g_selectedHash.empty() && g_hashes.empty() ? S_OK : E_FAIL);
            currentStage = 11;
            ApplyResponse(R"({"id":304,"op":"query","data":{"items":[{"hash":"test-a"},{"hash":"test-b"}]}})");
            ToggleQueueSelectionMode();
            g_panel.history.SelectedItems().Append(g_panel.history.Items().GetAt(0));
            ApplyResponse(R"({"id":305,"op":"query","data":{"items":[{"hash":"test-c"},{"hash":"test-a"},{"hash":"test-b"}]}})");
            winrt::check_hresult(g_queueSelectedHashes == std::vector<std::wstring>{L"test-a"} &&
                g_panel.history.SelectedItems().Size() == 1 && g_panel.queueAdd.IsEnabled() ? S_OK : E_FAIL);
            g_panel.history.SelectedItems().Append(g_panel.history.Items().GetAt(2));
            currentStage = 12;
            ApplyResponse(R"({"id":306,"op":"query","data":{"items":[{"hash":"test-a"}]}})");
            winrt::check_hresult(g_queueSelectedHashes == std::vector<std::wstring>{L"test-a", L"test-b"} &&
                g_panel.history.SelectedItems().Size() == 1 ? S_OK : E_FAIL);
            ApplyResponse(R"({"id":307,"op":"queryMore","data":{"items":[{"hash":"test-b"}]}})");
            winrt::check_hresult(g_queueSelectedHashes == std::vector<std::wstring>{L"test-a", L"test-b"} &&
                g_panel.history.SelectedItems().Size() == 2 ? S_OK : E_FAIL);
            ApplyResponse(R"({"id":308,"op":"query","data":{"items":[{"hash":"test-a"}]}})");
            g_panel.history.SelectedItems().Clear();
            winrt::check_hresult(g_queueSelectedHashes == std::vector<std::wstring>{L"test-b"} &&
                g_panel.queueAdd.IsEnabled() ? S_OK : E_FAIL);
            ApplyResponse(R"({"id":309,"op":"query","error":"Synthetic refresh failure"})");
            winrt::check_hresult(g_queueSelectedHashes == std::vector<std::wstring>{L"test-b"} &&
                g_panel.queueAdd.IsEnabled() && g_panel.status.Text() == L"Synthetic refresh failure"
                ? S_OK : E_FAIL);
            ApplyResponse(R"({"id":310,"op":"query","data":{"items":[{"hash":"test-b"}]}})");
            winrt::check_hresult(g_panel.history.SelectedItems().Size() == 1 ? S_OK : E_FAIL);
            ApplyResponse(R"({"id":311,"op":"query","data":{"items":[]}})");
            winrt::check_hresult(g_queueSelectedHashes == std::vector<std::wstring>{L"test-b"} &&
                g_panel.queueAdd.IsEnabled() ? S_OK : E_FAIL);
            currentStage = 13;
            ApplyResponse(R"({"id":312,"op":"query","data":{"items":[{"hash":"test-b"}]}})");
            // Model replies to in-flight deletes after entering queue selection.
            g_historyRemovalRequest = 313;
            ApplyResponse(R"({"id":313,"op":"delete","error":"Synthetic delete failure"})");
            winrt::check_hresult(g_queueSelectedHashes == std::vector<std::wstring>{L"test-b"} &&
                g_panel.history.SelectedItems().Size() == 1 ? S_OK : E_FAIL);
            g_historyRemovalRequest = 314;
            RemoveHistoryRow(0);
            ApplyResponse(R"({"id":314,"op":"delete","data":{"removedHash":"test-b"}})");
            winrt::check_hresult(g_queueSelectedHashes.empty() &&
                g_panel.history.SelectedItems().Size() == 0 && !g_panel.queueAdd.IsEnabled()
                ? S_OK : E_FAIL);
            currentStage = 14;
            ApplyResponse(R"({"id":315,"op":"query","data":{"items":[{"hash":"test-a"},{"hash":"test-b"}]}})");
            g_panel.history.SelectedItems().Append(g_panel.history.Items().GetAt(0));
            g_panel.history.SelectedItems().Append(g_panel.history.Items().GetAt(1));
            ApplyResponse(R"({"id":316,"op":"query","data":{"items":[{"hash":"test-a"}]}})");
            g_historyRemovalRequest = 317;
            ApplyResponse(R"({"id":317,"op":"delete","data":{"removedHash":"test-b"}})");
            ResetHistoryRemovalUndo();
            winrt::check_hresult(g_queueSelectedHashes == std::vector<std::wstring>{L"test-a"} &&
                g_panel.history.SelectedItems().Size() == 1 && g_panel.queueAdd.IsEnabled()
                ? S_OK : E_FAIL);
            ToggleQueueSelectionMode();
            winrt::check_hresult(g_queueSelectedHashes.empty() && !g_panel.queueAdd.IsEnabled() ? S_OK : E_FAIL);
            currentStage = 15;
            std::fprintf(stderr, "WinUI history: retained selection and preview keys\n");
            ApplyResponse(R"({"id":400,"op":"query","data":{"items":[{"hash":"test-a"},{"hash":"test-b"}]}})");
            g_panel.history.SelectedIndex(0);
            static std::vector<std::string> previewRequests;
            previewRequests.clear();
            struct RestoreRequest {
                PanelRequest previous;
                ~RestoreRequest() { g_request = previous; }
            } restoreRequest{g_request};
            g_request = +[](const std::uint8_t *bytes, std::size_t size) {
                previewRequests.emplace_back(reinterpret_cast<const char *>(bytes), size);
            };
            using winrt::Windows::System::VirtualKey;
            const auto requestAt = [&](std::size_t index) {
                return winrt::Windows::Data::Json::JsonObject::Parse(winrt::to_hstring(previewRequests.at(index)));
            };
            const auto requestAfter = [&](const wchar_t *operation, std::size_t from) {
                winrt::Windows::Data::Json::JsonObject found{nullptr};
                for (auto index = from; index < previewRequests.size(); ++index) {
                    auto request = requestAt(index);
                    if (request.GetNamedString(L"op") != operation) continue;
                    winrt::check_hresult(!found ? S_OK : E_FAIL);
                    found = request;
                }
                winrt::check_hresult(found ? S_OK : E_FAIL);
                return found;
            };
            const auto navigateFromPreview = [&](std::string const &bytes) {
                auto response = winrt::Windows::Data::Json::JsonObject::Parse(winrt::to_hstring(bytes));
                response.GetNamedObject(L"data").Insert(L"sourceRequest", winrt::Windows::Data::Json::JsonValue::CreateNumberValue(
                    static_cast<double>(g_latestPreviewRequestId)));
                ApplyResponse(winrt::to_string(response.Stringify()));
            };
            winrt::check_hresult(HandlePreviewKey(VirtualKey::Space, false, false, false, false) ? S_OK : E_FAIL);
            winrt::check_hresult(previewRequests.size() == 1 &&
                requestAt(0).GetNamedString(L"op") == L"previewToggle" &&
                requestAt(0).GetNamedString(L"hash") == L"test-a" ? S_OK : E_FAIL);
            HandlePreviewKey(VirtualKey::Space, true, false, false, false);
            winrt::check_hresult(previewRequests.size() == 1 ? S_OK : E_FAIL);
            currentStage = 16;
            const auto beforeRightPreview = previewRequests.size();
            HandlePreviewKey(VirtualKey::Right, false, false, false, false);
            const auto rightPreview = requestAfter(L"previewSelect", beforeRightPreview);
            winrt::check_hresult(g_selectedHash == L"test-b" &&
                rightPreview.GetNamedNumber(L"navigationDirection") == 1 ? S_OK : E_FAIL);
            const auto afterRightPreview = previewRequests.size();
            HandlePreviewKey(VirtualKey::Right, true, false, false, false);
            currentStage = 161;
            // Realization may request a card after ScrollIntoView. It must not
            // be mistaken for another preview/navigation operation.
            winrt::check_hresult(g_selectedHash == L"test-b" &&
                std::none_of(previewRequests.begin() + afterRightPreview, previewRequests.end(), [](auto const &request) {
                    return winrt::Windows::Data::Json::JsonObject::Parse(winrt::to_hstring(request))
                        .GetNamedString(L"op") == L"previewSelect";
                }) ? S_OK : E_FAIL);
            const auto beforeLeftPreview = previewRequests.size();
            navigateFromPreview(R"({"id":0,"op":"previewNavigation","data":{"direction":-1,"key":"ArrowLeft","ctrlKey":false}})");
            currentStage = 162;
            winrt::check_hresult(g_selectedHash == L"test-a" &&
                requestAfter(L"previewSelect", beforeLeftPreview).GetNamedNumber(L"navigationDirection") == -1 ? S_OK : E_FAIL);
            navigateFromPreview(R"({"id":0,"op":"previewNavigation","data":{"direction":1,"key":"Tab","ctrlKey":true}})");
            winrt::check_hresult(FilterIndex() == 1 ? S_OK : E_FAIL);
            navigateFromPreview(R"({"id":0,"op":"previewNavigation","data":{"direction":-1,"key":"Tab","ctrlKey":true}})");
            winrt::check_hresult(FilterIndex() == 0 ? S_OK : E_FAIL);
            currentStage = 17;
            const auto beforeEscape = previewRequests.size();
            HandlePreviewKey(VirtualKey::Escape, false, false, false, false);
            winrt::check_hresult(previewRequests.size() == beforeEscape + 1 &&
                requestAt(beforeEscape).GetNamedString(L"op") == L"dismiss" ? S_OK : E_FAIL);
            ToggleQueueSelectionMode();
            const auto beforeBlockedSpace = previewRequests.size();
            winrt::check_hresult(!HandlePreviewKey(VirtualKey::Space, false, false, false, false) &&
                previewRequests.size() == beforeBlockedSpace ? S_OK : E_FAIL);
            ToggleQueueSelectionMode();
            ApplyResponse(R"({"id":500,"op":"query","data":{"items":[]}})");
            const auto beforeEmptySpace = previewRequests.size();
            HandlePreviewKey(VirtualKey::Space, false, false, false, false);
            winrt::check_hresult(previewRequests.size() == beforeEmptySpace ? S_OK : E_FAIL);
            WindowProc(g_panel.window, kFocusHistory, 0, 0);
            currentStage = 18;
            ApplyResponse(R"({"id":600,"op":"query","data":{"items":[{"hash":"material-test","previewText":"Opaque content"}]}})");
            const auto selectedBeforeMaterialChange = g_selectedHash;
            winrt::check_hresult(!ConfigureAcrylicBackdrop(false) && !g_panel.xamlSource.SystemBackdrop() ? S_OK : E_FAIL);
            const std::vector<winrt::Microsoft::UI::Xaml::FrameworkElement> dockViews{
                g_panel.root, g_panel.tagManager->Root()};
            const auto canvasColor = [](const auto &view) {
                return view.template as<winrt::Microsoft::UI::Xaml::Controls::Grid>().Background()
                    .template as<winrt::Microsoft::UI::Xaml::Media::SolidColorBrush>().Color();
            };
            WindowProc(g_panel.window, kSetTheme, 1, 0);
            for (const auto &view : dockViews) {
                const auto color = canvasColor(view);
                winrt::check_hresult(color.A == 255 && color.R == 246 && color.G == 247 && color.B == 249 ? S_OK : E_FAIL);
            }
            WindowProc(g_panel.window, kSetTheme, 2, 0);
            for (const auto &view : dockViews) {
                const auto color = canvasColor(view);
                winrt::check_hresult(color.A == 255 && color.R == 23 && color.G == 27 && color.B == 34 ? S_OK : E_FAIL);
            }
            const bool supported = winrt::Microsoft::UI::Composition::SystemBackdrops::DesktopAcrylicController::IsSupported();
            winrt::check_hresult(ConfigureAcrylicBackdrop(true) == supported ? S_OK : E_FAIL);
            winrt::check_hresult(static_cast<bool>(g_panel.xamlSource.SystemBackdrop()) == supported ? S_OK : E_FAIL);
            for (const auto &view : dockViews) {
                winrt::check_hresult(canvasColor(view).A == (supported ? 0 : 255) ? S_OK : E_FAIL);
            }
            // The separate queue window must stay opaque regardless of dock Acrylic.
            winrt::check_hresult(canvasColor(g_panel.queueView->Root()).A == 255 ? S_OK : E_FAIL);
            // 深色默认卡片保持 100% 原生实心；浅色默认卡片应用 90% (alpha=230) 柔和玻璃半透明白底。
            winrt::check_hresult(g_panel.rows[0].surface.Background()
                .as<winrt::Microsoft::UI::Xaml::Media::SolidColorBrush>().Color().A == 255 ? S_OK : E_FAIL);
            if (!vpaste::winui::HighContrastEnabled()) {
                WindowProc(g_panel.window, kSetTheme, 1, 0);
                const auto lightSurfaceColor = g_panel.rows[0].surface.Background()
                    .as<winrt::Microsoft::UI::Xaml::Media::SolidColorBrush>().Color();
                winrt::check_hresult(lightSurfaceColor.A == 230 &&
                    lightSurfaceColor.R == 255 && lightSurfaceColor.G == 255 && lightSurfaceColor.B == 255 ? S_OK : E_FAIL);
                WindowProc(g_panel.window, kSetTheme, 2, 0);
            }
            winrt::check_hresult(g_selectedHash == selectedBeforeMaterialChange && g_panel.history.Items().Size() == 1 ? S_OK : E_FAIL);
            WindowProc(g_panel.window, kSetTheme, 0, 0);
            currentStage = 19;
            winrt::check_hresult(g_panel.commands.Children().Size() == 7 && g_panel.commands.Children().GetAt(2) == g_panel.undoDelete &&
                g_panel.commands.Orientation() == winrt::Microsoft::UI::Xaml::Controls::Orientation::Horizontal &&
                g_panel.commands.Spacing() == 8 ? S_OK : E_FAIL);
            const bool originalEnglish = vpaste::winui::translations.empty();
            for (const bool english : {false, true}) {
                WindowProc(g_panel.window, kSetLanguage, english, 0);
                RequestHistory(); // Selecting the already active first tab need not issue a query.
                for (std::uint32_t filter = 0; filter < 7; ++filter) {
                    g_panel.filter.SelectedItem(g_panel.filter.Items().GetAt(filter));
                    winrt::check_hresult(FilterIndex() == static_cast<int>(filter) &&
                        requestAt(previewRequests.size() - 1).GetNamedString(L"filter") == FilterValue(filter)
                        ? S_OK : E_FAIL);
                }
                const auto selectedFilter = g_panel.filter.SelectedItem();
                UpdateFilterLabels();
                winrt::check_hresult(g_panel.filter.SelectedItem() == selectedFilter &&
                    g_panel.filter.Items().Size() == 7 ? S_OK : E_FAIL);
                for (std::uint32_t index = 0; index < g_panel.filter.Items().Size(); ++index) {
                    const auto tab = g_panel.filter.Items().GetAt(index)
                        .as<winrt::Microsoft::UI::Xaml::Controls::SelectorBarItem>();
                    const auto padding = tab.Padding();
                    winrt::check_hresult(tab.VerticalContentAlignment() ==
                        winrt::Microsoft::UI::Xaml::VerticalAlignment::Center &&
                        padding.Top == 0 && padding.Bottom == 0 ? S_OK : E_FAIL);
                }
                for (const auto &action : {g_panel.queueOpen, g_panel.settings,
                         g_panel.appActions->ToolsButton(), g_panel.appActions->UpdateButton()}) {
                    winrt::check_hresult(!winrt::Microsoft::UI::Xaml::Automation::AutomationProperties::GetName(action).empty() ? S_OK : E_FAIL);
                }
                using namespace winrt::Microsoft::UI::Xaml::Controls;
                winrt::check_hresult(ReadAnimatedIcon(g_panel.settings) && g_panel.queueOpen.Content().try_as<FontIcon>() &&
                    g_panel.appActions->UpdateButton().Content().as<Grid>().Children().GetAt(0).try_as<PathIcon>() &&
                    g_panel.appActions->ToolsButton().Content().try_as<PathIcon>() ? S_OK : E_FAIL);
                currentStage = 20;
                for (const auto theme : {1, 2}) {
                    WindowProc(g_panel.window, kSetTheme, theme, 0);
                    for (const float width : {640.0f, 960.0f}) {
                        g_panel.root.Width(width);
                        UpdateSearchWidth();
                        g_panel.search.Visibility(winrt::Microsoft::UI::Xaml::Visibility::Visible);
                        g_panel.root.Measure({width, 560});
                        g_panel.root.Arrange({0, 0, width, 560});
                        g_panel.root.UpdateLayout();
                        const auto commandPosition = g_panel.commands.TransformToVisual(g_panel.root).TransformPoint({0, 0});
                        const auto filterPosition = g_panel.filterScroll.TransformToVisual(g_panel.root).TransformPoint({0, 0});
                        const bool fits = g_panel.commands.ActualWidth() <= width - kHeaderInset * 2 + 1 &&
                            g_panel.searchField.ActualWidth() >= 120 &&
                            filterPosition.X + g_panel.filterScroll.ActualWidth() <= commandPosition.X + 1 &&
                            commandPosition.X + g_panel.commands.ActualWidth() <= width - kHeaderInset + 1 &&
                            g_panel.history.ActualHeight() >= kCardHeight + 24 &&
                            g_panel.root.RowDefinitions().Size() == 2 &&
                            g_panel.root.RowDefinitions().GetAt(0).Height().Value == kHeaderHeight;
                        if (!fits) std::fprintf(stderr,
                            "WinUI layout: english=%d theme=%d width=%.0f actual=%.1f commands=%.1f search=%.1f filter=[%.1f,%.1f] commandX=%.1f history=%.1f\n",
                            english, theme, width, g_panel.root.ActualWidth(), g_panel.commands.ActualWidth(),
                            g_panel.searchField.ActualWidth(), filterPosition.X, g_panel.filterScroll.ActualWidth(),
                            commandPosition.X, g_panel.history.ActualHeight());
                        winrt::check_hresult(fits ? S_OK : E_FAIL);
                        if (english && width == 640) {
                            // ScrollViewer publishes its extent asynchronously;
                            // verify the measured host and routing here, not a stale extent.
                            winrt::check_hresult(g_panel.filterScroll.HorizontalScrollMode() ==
                                winrt::Microsoft::UI::Xaml::Controls::ScrollMode::Enabled &&
                                g_panel.filterScroll.Content() == g_panel.filterStrip ? S_OK : E_FAIL);
                        }
                    }
                }
            }
            currentStage = 21;
            auto &card = g_panel.rows[0];
            card.itemType = L"Image";
            UpdateCardContent(card, L"Synthetic image caption");
            card.image.Visibility(winrt::Microsoft::UI::Xaml::Visibility::Visible);
            card.preview.MaxLines(1);
            card.tags.Text(L"Work");
            card.tags.Visibility(winrt::Microsoft::UI::Xaml::Visibility::Visible);
            card.dimensions.Text(L"1920 × 1080");
            card.dimensions.Visibility(winrt::Microsoft::UI::Xaml::Visibility::Visible);
            // Measure the card independently of ListView's deferred realization.
            card.surface.Measure({static_cast<float>(kCardWidth + 16), static_cast<float>(kCardHeight)});
            card.surface.Arrange({0, 0, static_cast<float>(kCardWidth + 16), static_cast<float>(kCardHeight)});
            const auto dimensionsPosition = card.dimensions.TransformToVisual(card.surface).TransformPoint({0, 0});
            const auto timePosition = card.time.TransformToVisual(card.surface).TransformPoint({0, 0});
            const bool cardFits = card.dimensions.ActualHeight() > 0 &&
                dimensionsPosition.Y + card.dimensions.ActualHeight() <= kCardHeight &&
                timePosition.Y + card.time.ActualHeight() <= kCardHeaderHeight &&
                card.surface.Width() == kCardWidth && card.surface.Height() == kCardHeight;
            if (!cardFits) std::fprintf(stderr,
                "WinUI card layout: surface=%.1fx%.1f dimensions=[%.1f,%.1f] time=[%.1f,%.1f]\n",
                card.surface.ActualWidth(), card.surface.ActualHeight(), dimensionsPosition.Y,
                card.dimensions.ActualHeight(), timePosition.Y, card.time.ActualHeight());
            winrt::check_hresult(cardFits ? S_OK : E_FAIL);
            g_panel.root.ClearValue(winrt::Microsoft::UI::Xaml::FrameworkElement::WidthProperty());
            g_panel.filter.SelectedItem(g_panel.filter.Items().GetAt(0));
            WindowProc(g_panel.window, kSetLanguage, originalEnglish, 0);
            WindowProc(g_panel.window, kSetTheme, 0, 0);
            currentStage = 22;
            std::fprintf(stderr, "WinUI history: dock geometry\n");
            g_panel.search.Visibility(winrt::Microsoft::UI::Xaml::Visibility::Collapsed);
            const auto savedLayout = g_dockedLayout;
            const auto checkDockedClient = [](const PanelLayout &layout) {
                RECT outer{}, client{};
                POINT origin{};
                winrt::check_bool(GetWindowRect(g_panel.window, &outer));
                winrt::check_bool(GetClientRect(g_panel.window, &client));
                winrt::check_bool(ClientToScreen(g_panel.window, &origin));
                const bool fits = outer.left == layout.x && outer.top == layout.y &&
                    outer.right - outer.left == layout.width && outer.bottom - outer.top == layout.height &&
                    origin.x == layout.x && origin.y == layout.y &&
                    client.right == layout.width && client.bottom == layout.height &&
                    (GetWindowLongPtrW(g_panel.window, GWL_STYLE) & WS_CAPTION) == 0 &&
                    (GetWindowLongPtrW(g_panel.window, GWL_EXSTYLE) & WS_EX_TOOLWINDOW) != 0;
                if (!fits) std::fprintf(stderr,
                    "WinUI dock: target=[%d,%d,%d,%d], outer=[%ld,%ld,%ld,%ld], client=[%ld,%ld], origin=[%ld,%ld], style=0x%llX\n",
                    layout.x, layout.y, layout.width, layout.height, outer.left, outer.top, outer.right - outer.left,
                    outer.bottom - outer.top, client.right, client.bottom, origin.x, origin.y,
                    static_cast<unsigned long long>(GetWindowLongPtrW(g_panel.window, GWL_STYLE)));
                winrt::check_hresult(fits ? S_OK : E_FAIL);
            };
            winrt::check_hresult(vpaste_winui_set_layout(nullptr) == E_INVALIDARG ? S_OK : E_FAIL);
            for (const double dpi : {1.0, 1.5, 2.0}) {
                const PanelLayout layout{static_cast<int>(-1920 * dpi), static_cast<int>(778 * dpi),
                    static_cast<int>(1920 * dpi), static_cast<int>(302 * dpi), dpi, 1};
                winrt::check_hresult(vpaste_winui_set_layout(&layout));
                checkDockedClient(layout);
            }
            winrt::check_hresult(vpaste_winui_set_layout(&savedLayout));
            SetQueueViewActive(true);
            winrt::check_hresult(g_panel.queueWindow && g_panel.queueWindow->Handle() != g_panel.window &&
                IsWindowVisible(g_panel.queueWindow->Handle()) &&
                (GetWindowLongPtrW(g_panel.window, GWL_STYLE) & WS_CAPTION) == 0 ? S_OK : E_FAIL);
            RECT queueBounds{}; GetWindowRect(g_panel.queueWindow->Handle(), &queueBounds);
            winrt::check_hresult(SendMessageW(g_panel.queueWindow->Handle(), WM_NCHITTEST, 0,
                MAKELPARAM(queueBounds.left + 1, (queueBounds.top + queueBounds.bottom) / 2)) == HTCLIENT ? S_OK : E_FAIL);
            SetVisible(false);
            winrt::check_hresult(IsWindowVisible(g_panel.queueWindow->Handle()) && !IsWindowVisible(g_panel.window) ? S_OK : E_FAIL);
            ShowQueueWithoutActivation();
            winrt::check_hresult(!IsWindowVisible(g_panel.window) ? S_OK : E_FAIL);
            SetVisible(true, false);
            SetQueueViewActive(false);
            checkDockedClient(savedLayout);
            SetTagManagerActive(true);
            winrt::check_hresult((GetWindowLongPtrW(g_panel.window, GWL_STYLE) & WS_CAPTION) != 0 ? S_OK : E_FAIL);
            SetTagManagerActive(false);
            checkDockedClient(savedLayout);
            currentStage = 23;
            using namespace winrt::Microsoft::UI::Xaml;
            using namespace winrt::Microsoft::UI::Xaml::Controls;
            winrt::check_hresult(queueRoot.RowDefinitions().Size() == 4 &&
                queueRoot.RowDefinitions().GetAt(1).Height().GridUnitType == GridUnitType::Star &&
                queueRoot.RowDefinitions().GetAt(3).Height().GridUnitType == GridUnitType::Auto ? S_OK : E_FAIL);
            const auto queueCommands = queueRoot.Children().GetAt(0).as<Grid>().Children().GetAt(2).as<StackPanel>().Children();
            winrt::check_hresult(queueCommands.Size() == 3 &&
                queueCommands.GetAt(0).Visibility() == Visibility::Collapsed &&
                Automation::AutomationProperties::GetAutomationId(queueCommands.GetAt(1)) == L"queue-reverse" &&
                Automation::AutomationProperties::GetAutomationId(queueCommands.GetAt(2)) == L"queue-clear" ? S_OK : E_FAIL);
            g_panel.queueView->SetState(winrt::Windows::Data::Json::JsonObject::Parse(
                LR"({"revision":20,"busy":false,"capacity":100,"items":[{"hash":"layout-row","itemType":"Text","previewContent":"Long queue text should stay inside one surface","appSource":"Test"}],"undoHash":null})"));
            const auto queueCard = rows.Children().GetAt(0).as<Border>();
            const auto queueRow = queueCard.Child().as<Grid>();
            const auto paste = queueRow.Children().GetAt(0).as<Button>();
            const auto handle = queueRow.Children().GetAt(2).as<Button>();
            winrt::check_hresult(Automation::AutomationProperties::GetAutomationId(paste) == L"queue-paste" &&
                Grid::GetColumn(paste) == 1 && Automation::AutomationProperties::GetAutomationId(handle) == L"queue-handle" &&
                Grid::GetColumn(handle) == 0 &&
                queueCard.BorderThickness().Left > 0 && queueCard.BorderThickness().Bottom > 0 &&
                queueCard.CornerRadius().TopLeft > 0 && queueCard.CornerRadius().BottomRight > 0 ? S_OK : E_FAIL);
            const auto rowActions = queueRow.Children().GetAt(1).as<StackPanel>();
            for (std::uint32_t index = 0; index < rowActions.Children().Size(); ++index) {
                const auto action = rowActions.Children().GetAt(index).as<Button>();
                winrt::check_hresult(action.Width() == vpaste::winui::CompactActionSize &&
                    !Automation::AutomationProperties::GetName(action).empty() ? S_OK : E_FAIL);
            }
            winrt::Windows::Data::Json::JsonArray capacityItems;
            for (int index = 0; index < 100; ++index) {
                winrt::Windows::Data::Json::JsonObject item;
                item.Insert(L"hash", winrt::Windows::Data::Json::JsonValue::CreateStringValue(
                    L"queue-capacity-" + std::to_wstring(index)));
                item.Insert(L"previewText", winrt::Windows::Data::Json::JsonValue::CreateStringValue(L"Synthetic queue item"));
                capacityItems.Append(item);
            }
            auto capacityState = winrt::Windows::Data::Json::JsonObject::Parse(LR"({"revision":21,"busy":false,"capacity":100,"undoHash":null})");
            capacityState.Insert(L"items", capacityItems);
            g_panel.queueView->SetState(capacityState);
            winrt::check_hresult(rows.Children().Size() == 100 &&
                heading.Children().GetAt(1).as<TextBlock>().Text() == L"100 / 100" ? S_OK : E_FAIL);
            currentStage = 24;
            const auto addRow = tagRoot.Children().GetAt(1).as<Grid>();
            const auto addField = addRow.Children().GetAt(1).as<TextBox>();
            for (const bool english : {false, true}) {
                vpaste::winui::UseLanguage(english);
                g_panel.queueView->RefreshLanguage();
                g_panel.tagManager->RefreshLanguage();
                for (const float width : {360.0f, 640.0f, 960.0f}) {
                    for (const auto &view : {queueRoot, tagRoot}) {
                        view.Width(width);
                        view.Measure({width, 520});
                        view.Arrange({0, 0, width, 520});
                        view.UpdateLayout();
                    }
                    const auto addPosition = addField.TransformToVisual(addRow).TransformPoint({0, 0});
                    const auto addButton = addRow.Children().GetAt(2).as<Button>();
                    const auto buttonPosition = addButton.TransformToVisual(addRow).TransformPoint({0, 0});
                    winrt::check_hresult(addField.ActualWidth() > 100 &&
                        addPosition.X + addField.ActualWidth() <= buttonPosition.X &&
                        buttonPosition.X + addButton.ActualWidth() <= addRow.ActualWidth() + 1 ? S_OK : E_FAIL);
                }
            }
            queueRoot.Width(vpaste::winui::QueueContentWidth);
            tagRoot.ClearValue(FrameworkElement::WidthProperty());
            vpaste::winui::UseLanguage(originalEnglish);
            g_panel.queueView->RefreshLanguage();
            g_panel.tagManager->RefreshLanguage();
            const auto dialog = vpaste::winui::MakeConfirmationDialog(g_panel.root,
                L"Confirm", L"Synthetic confirmation", L"Delete", L"Cancel");
            winrt::check_hresult(dialog.XamlRoot() == g_panel.root.XamlRoot() &&
                dialog.RequestedTheme() == g_panel.root.ActualTheme() &&
                dialog.DefaultButton() == ContentDialogButton::Close &&
                dialog.PrimaryButtonText() == L"Delete" && dialog.CloseButtonText() == L"Cancel" ? S_OK : E_FAIL);
            currentStage = 25;
            winrt::check_hresult(ParseColor(L"#abc")->R == 170 && ParseColor(L"#123456")->B == 86 &&
                ParseColor(L"#12345680")->A == 128 && !ParseColor(L"#not-a-color") && !ParseColor(L"") ? S_OK : E_FAIL);
            const std::uint64_t clock = 1800000000000;
            for (const bool english : {false, true}) {
                vpaste::winui::UseLanguage(english);
                winrt::check_hresult(FormatCardTime(0, clock).empty() &&
                    FormatCardTime(clock, clock) == Text(L"Just now") &&
                    FormatCardTime(clock - 120000, clock) == (english ? L"2m ago" : L"2分钟前") &&
                    FormatCardTime(clock - 10000, clock) == (english ? L"10s ago" : L"10秒前") &&
                    FormatCardTime(clock - 10ULL * 86400000, clock) == (english ? L"10d ago" : L"10天前") &&
                    FormatCardTime(clock - 30ULL * 86400000, clock) == (english ? L"1mo ago" : L"1个月前") &&
                    FormatCardTime(clock - 365ULL * 86400000, clock) == (english ? L"1y ago" : L"1年前") ? S_OK : E_FAIL);
            }
            {
                const vpaste::winui::LanguageScope language;
                vpaste::winui::SetTranslations({
                    {L"1mo ago", L"hace 1 mes"}, {L"{count}mo ago", L"Hace {count} meses"}});
                const bool singular = FormatCardTime(clock - 30ULL * 86400000, clock) == L"hace 1 mes" &&
                    FormatCardTime(clock - 60ULL * 86400000, clock) == L"Hace 2 meses";
                winrt::check_hresult(singular ? S_OK : E_FAIL);
            }
            vpaste::winui::UseLanguage(originalEnglish);
            currentStage = 26;
            std::fprintf(stderr, "WinUI history: content and dynamic tabs\n");
            ApplyResponse(R"({"id":900,"op":"query","data":{"items":[
                {"hash":"polish-text","itemType":"Text","previewText":"Readable text content","time":1800000000000},
                {"hash":"polish-image","itemType":"Image","previewText":"A photo","tags":[{"id":1,"name":"Work"}]},
                {"hash":"polish-file","itemType":"File","previewText":"report.pdf\nnotes.txt"},
                {"hash":"polish-link","itemType":"Link","previewText":"Reference\nhttps://example.com"},
                {"hash":"polish-color","itemType":"Color","previewText":"#0B86FF"},
                {"hash":"polish-long","itemType":"TextFile","previewText":"Long source content","appSource":"A very long source application name that must not overlap the timestamp"}
            ],"hasMore":false}})");
            winrt::check_hresult(g_panel.rows.size() == 6 &&
                g_panel.rows[0].mediaFrame.Visibility() == Visibility::Collapsed &&
                g_panel.rows[1].mediaFrame.Visibility() == Visibility::Visible &&
                g_panel.rows[4].colorSwatch.Background().as<Media::SolidColorBrush>().Color().B == 255 &&
                IsCardAction(g_panel.rows[0].favoriteButton) && !IsCardAction(g_panel.rows[0].surface) ? S_OK : E_FAIL);
            const auto cardFlyout = EnsureCardContextMenu(g_panel.rows[0], g_hashes[0]);
            const auto pasteCard = CardShortcutGrid(cardFlyout).Children().GetAt(0).as<Button>();
            winrt::check_hresult(CardCommandIcon(pasteCard) &&
                winrt::unbox_value<winrt::hstring>(ToolTipService::GetToolTip(pasteCard)).ends_with(L" (Enter)") ? S_OK : E_FAIL);
            ApplyResponse(R"({"id":901,"op":"tags","data":{"items":[{"id":1,"name":"Work"},{"id":2,"name":"Notes"}]}})");
            winrt::check_hresult(DynamicTab(L"record:1") && DynamicTab(L"record:2") ? S_OK : E_FAIL);
            g_panel.customTabs.SelectedItem(DynamicTab(L"record:1"));
            winrt::check_hresult(g_selectedTagName == L"Work" && !g_panel.filter.SelectedItem() &&
                requestAt(previewRequests.size() - 1).GetNamedString(L"tagName") == L"Work" ? S_OK : E_FAIL);
            g_panel.filter.SelectedItem(g_panel.filter.Items().GetAt(2));
            winrt::check_hresult(g_selectedTagId == 0 &&
                requestAt(previewRequests.size() - 1).GetNamedString(L"filter") == L"File" ? S_OK : E_FAIL);
            g_panel.tagFilter.SelectedIndex(2);
            winrt::check_hresult(requestAt(previewRequests.size() - 1).GetNamedString(L"filter") == L"File" &&
                requestAt(previewRequests.size() - 1).GetNamedString(L"tagName") == L"Notes" ? S_OK : E_FAIL);
            g_panel.filter.SelectedItem(g_panel.filter.Items().GetAt(0));
            g_panel.customTabs.SelectedItem(DynamicTab(L"record:1"));
            ApplyResponse(R"({"id":902,"op":"tags","data":{"items":[{"id":2,"name":"Notes"}]}})");
            winrt::check_hresult(g_selectedTagId == 0 && g_panel.filter.SelectedItem() ==
                g_panel.filter.Items().GetAt(0) ? S_OK : E_FAIL);
            ApplyResponse(R"({"id":903,"op":"tags","data":{"items":[{"id":1,"name":"Work"},{"id":2,"name":"Notes"}]}})");
            ToggleQueueSelectionMode();
            winrt::check_hresult(g_panel.cancelSelection.Visibility() == Visibility::Visible &&
                g_panel.rows[0].actions.Visibility() == Visibility::Collapsed ? S_OK : E_FAIL);
            ToggleQueueSelectionMode();
            currentStage = 27;
            g_panel.search.Text(L"no-match");
            if (g_searchTimer) g_searchTimer.Stop();
            ApplyResponse(R"({"id":910,"op":"query","data":{"items":[],"hasMore":false}})");
            winrt::check_hresult(g_panel.emptyState.Visibility() == Visibility::Visible &&
                g_panel.resetFilters.Visibility() == Visibility::Visible &&
                g_panel.loading.Visibility() == Visibility::Collapsed ? S_OK : E_FAIL);
            ApplyResponse(R"({"id":920,"op":"query","error":"Synthetic recoverable query error"})");
            winrt::check_hresult(g_panel.retry.Visibility() == Visibility::Visible &&
                g_panel.resetFilters.Visibility() == Visibility::Collapsed ? S_OK : E_FAIL);
            RequestHistory();
            winrt::check_hresult(g_panel.loading.Visibility() == Visibility::Collapsed &&
                g_panel.emptyState.Visibility() == Visibility::Collapsed ? S_OK : E_FAIL);
            g_panel.search.Text(L"");
            if (g_searchTimer) g_searchTimer.Stop();
            ApplyResponse(R"({"id":930,"op":"query","data":{"items":[],"hasMore":false}})");
            winrt::check_hresult(g_panel.emptyState.Children().GetAt(1).as<TextBlock>().Text() ==
                Text(L"Your clipboard shelf is empty") ? S_OK : E_FAIL);
            currentStage = 28;
            ApplyResponse(R"({"id":940,"op":"copy","error":"Synthetic copy failure"})");
            winrt::check_hresult(g_panel.feedback.IsOpen() &&
                g_panel.feedback.Severity() == InfoBarSeverity::Error && g_panel.feedback.IsClosable() ? S_OK : E_FAIL);
            ShowFeedback(Text(L"Copied"));
            winrt::check_hresult(g_panel.feedback.IsOpen() &&
                g_panel.feedback.Severity() == InfoBarSeverity::Success && g_feedbackTimer.IsRunning() ? S_OK : E_FAIL);
            DismissFeedback();
            winrt::check_hresult(!g_panel.feedback.IsOpen() && !g_feedbackTimer.IsRunning() ? S_OK : E_FAIL);
            g_panel.tagManager->SetTags(winrt::Windows::Data::Json::JsonArray::Parse(L"[]"));
            winrt::check_hresult(tagRoot.Children().GetAt(5).as<StackPanel>().Visibility() == Visibility::Visible &&
                tagRoot.Children().GetAt(0).as<Grid>().Children().GetAt(2).as<TextBlock>().Text() ==
                    (originalEnglish ? L"0 tags" : L"0 个标签") ? S_OK : E_FAIL);
            currentStage = 29;
            for (const bool queue : {false, true, false}) {
                if (queue) SetQueueViewActive(true);
                else SetTagManagerActive(true);
                co_await NextNativeFrame();
                auto view = queue ? g_panel.queueView->Root() : g_panel.xamlSource.Content().as<FrameworkElement>();
                view.UpdateLayout();
                RECT client{};
                const auto handle = queue ? g_panel.queueWindow->Handle() : g_panel.window;
                winrt::check_bool(GetClientRect(handle, &client));
                const auto dpiScale = GetDpiForWindow(handle) / 96.0;
                const bool fills = std::abs(view.ActualWidth() - client.right / dpiScale) < 1 &&
                    std::abs(view.ActualHeight() - client.bottom / dpiScale) < 1 &&
                    std::abs(view.ActualWidth() - vpaste::winui::QueueContentWidth) < 1 &&
                    std::abs(view.ActualHeight() - (queue ? vpaste::winui::QueueContentHeight
                        : vpaste::winui::TagContentHeight)) < 1;
                if (!fills) std::fprintf(stderr,
                    "WinUI management content bounds: queue=%d view=%.1fx%.1f client=%ldx%ld dpi=%.1f\n",
                    queue, view.ActualWidth(), view.ActualHeight(), client.right, client.bottom, dpiScale);
                winrt::check_hresult(fills ? S_OK : E_FAIL);
                MINMAXINFO limits{};
                SendMessageW(handle, WM_GETMINMAXINFO, 0, reinterpret_cast<LPARAM>(&limits));
                const auto frameWidth = (GetSystemMetricsForDpi(SM_CXSIZEFRAME, GetDpiForWindow(g_panel.window)) +
                    GetSystemMetricsForDpi(SM_CXPADDEDBORDER, GetDpiForWindow(g_panel.window))) * 2;
                winrt::check_hresult(limits.ptMinTrackSize.x >= 360 * dpiScale &&
                    limits.ptMinTrackSize.x <= 360 * dpiScale + frameWidth &&
                    limits.ptMinTrackSize.y >= 320 * dpiScale ? S_OK : E_FAIL);
                if (queue) SetQueueViewActive(false);
                else SetTagManagerActive(false);
            }
            currentStage = 31;
            const auto assetUri = vpaste::winui::LocalAssetUri(L"C:\\素材\\image #1 100%.png");
            const auto escapedUri = std::wstring{assetUri.RawUri()};
            // AbsoluteUri canonically displays a literal '#' in a file path;
            // the original escaped path must survive without becoming a fragment.
            winrt::check_hresult(escapedUri.find(L"%23") != std::wstring::npos &&
                escapedUri.find(L"%25") != std::wstring::npos && assetUri.Fragment().empty() ? S_OK : E_FAIL);
            bool remoteRejected = false;
            try { (void)vpaste::winui::LocalAssetUri(L"https://example.com/image.png"); }
            catch (const winrt::hresult_invalid_argument &) { remoteRejected = true; }
            winrt::check_hresult(remoteRejected ? S_OK : E_FAIL);
            currentStage = 32;
            const auto fixtureCard = [](char const *json) {
                using namespace winrt::Windows::Data::Json;
                auto response = JsonObject::Parse(winrt::to_hstring(json));
                const auto hash = std::wstring{response.GetNamedObject(L"data").GetNamedString(L"hash")};
                RequestCardDetails(hash);
                response.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(FindCard(hash)->cardRequestId)));
                ApplyResponse(winrt::to_string(response.Stringify()));
            };
            ApplyResponse(R"({"id":950,"op":"query","data":{"items":[{"hash":"rich-test","itemType":"Text"},{"hash":"link-test","itemType":"Link"},{"hash":"files-test","itemType":"File"}]}})");
            fixtureCard(R"({"op":"card","data":{"hash":"rich-test","isRichText":true,"displayText":"plain fallback","rich":{"darkCanvas":true,"blocks":[{"runs":[{"text":"A😀"},{"text":"强调","bold":true,"italic":true,"underline":true,"foreground":{"r":255,"g":255,"b":255},"backgroundColor":{"r":50,"g":100,"b":150}},{"text":"code","mono":true},{"image":"C:\\cache\\missing #1.png"}],"rows":[]},{"runs":[],"rows":[[[{"text":"列一"}],[{"text":"列二"}]],[[{"text":"值一"}],[{"text":"值二"}]]]}]}}})");
            const auto &richCard = g_panel.rows[0];
            winrt::check_hresult(richCard.richFrame.Child() ? S_OK : E_FAIL);
            const auto richViewport = richCard.richFrame.Child().as<ScrollView>();
            const auto richStack = richViewport.Content().as<StackPanel>();
            const auto richText = richStack.Children().GetAt(0).as<RichTextBlock>();
            const auto paragraph = richText.Blocks().GetAt(0).as<Documents::Paragraph>();
            const auto styledRun = paragraph.Inlines().GetAt(1).as<Documents::Run>();
            const auto highlightRange = richText.TextHighlighters().GetAt(0).Ranges().GetAt(0);
            std::fprintf(stderr, "WinUI rich content: visible=%d preview=%d badge=%d selectable=%d weight=%u style=%d underline=%u range=%d,%d inlines=%u\n",
                static_cast<int>(richCard.richFrame.Visibility()), static_cast<int>(richCard.preview.Visibility()),
                static_cast<int>(richCard.richBadgeFrame.Visibility()), richText.IsTextSelectionEnabled(), styledRun.FontWeight().Weight,
                static_cast<int>(styledRun.FontStyle()), static_cast<unsigned>(styledRun.TextDecorations()),
                highlightRange.StartIndex, highlightRange.Length, paragraph.Inlines().Size());
            winrt::check_hresult(richCard.richFrame.Visibility() == Visibility::Visible &&
                richCard.preview.Visibility() == Visibility::Collapsed &&
                richCard.richBadgeFrame.Visibility() == Visibility::Visible && !richText.IsTextSelectionEnabled() &&
                styledRun.FontWeight().Weight == 700 &&
                styledRun.FontStyle() == winrt::Windows::UI::Text::FontStyle::Italic &&
                styledRun.TextDecorations() == winrt::Windows::UI::Text::TextDecorations::Underline &&
                highlightRange.StartIndex == 3 && highlightRange.Length == 2 &&
                paragraph.Inlines().GetAt(2).as<Documents::Run>().FontFamily().Source() == L"Consolas" &&
                paragraph.Inlines().GetAt(3).try_as<Documents::InlineUIContainer>() ? S_OK : E_FAIL);
            const auto table = richStack.Children().GetAt(1).as<ScrollViewer>().Content().as<Grid>();
            winrt::check_hresult(table.ColumnDefinitions().Size() == 2 && table.RowDefinitions().Size() == 2 &&
                table.Children().Size() == 4 && richViewport.Background().as<Media::SolidColorBrush>().Color().R == 36
                ? S_OK : E_FAIL);
            currentStage = 33;
            std::fprintf(stderr, "WinUI history: link/file detail fixtures\n");
            fixtureCard(R"({"op":"card","data":{"hash":"link-test","displayTitle":"Reference","displaySubtitle":"https://example.com/path"}})");
            fixtureCard(R"({"op":"card","data":{"hash":"files-test","fileCount":3,"displaySubtitle":"notes.md\nreport.pdf\nphoto.png"}})");
            winrt::check_hresult(g_panel.rows[1].preview.Text() == L"Reference" &&
                g_panel.rows[1].subtitle.Text() == L"https://example.com/path" &&
                g_panel.rows[2].dimensionsFrame &&
                g_panel.rows[2].preview.Text() == winrt::hstring{L"3"} + Text(L" files") &&
                g_panel.rows[2].subtitle.Visibility() == Visibility::Visible ? S_OK : E_FAIL);
            // Invoke the same native controls exposed to users. No real clipboard
            // action runs: the request callback here records synthetic messages.
            currentStage = 34;
            SetQueueViewActive(true);
            g_panel.queueView->SetState(winrt::Windows::Data::Json::JsonObject::Parse(LR"({"revision":50,"busy":false,"capacity":100,"undoHash":null,"items":[{"hash":"q-a","previewText":"First"},{"hash":"q-b","previewText":"Second"}]})"));
            auto invoke = [](const Button &button) {
                Automation::Peers::ButtonAutomationPeer peer{button};
                peer.GetPattern(Automation::Peers::PatternInterface::Invoke)
                    .as<Automation::Provider::IInvokeProvider>().Invoke();
            };
            const auto queueActions = rows.Children().GetAt(0).as<Border>().Child().as<Grid>()
                .Children().GetAt(1).as<StackPanel>();
            winrt::check_hresult(queueActions.Children().Size() == 1 ? S_OK : E_FAIL);
            const auto moveMenu = rows.Children().GetAt(0).as<Border>().Child().as<Grid>().Children().GetAt(0)
                .as<Button>().ContextFlyout().as<MenuFlyout>();
            winrt::check_hresult(moveMenu.Items().Size() == 2 &&
                !moveMenu.Items().GetAt(0).as<MenuFlyoutItem>().IsEnabled() &&
                moveMenu.Items().GetAt(1).as<MenuFlyoutItem>().IsEnabled() ? S_OK : E_FAIL);
            currentStage = 341;
            const auto beforeQueuePaste = previewRequests.size();
            invoke(rows.Children().GetAt(0).as<Border>().Child().as<Grid>().Children().GetAt(0).as<Button>());
            co_await NextNativeFrame();
            const auto queuePasteRequest = requestAfter(L"queuePaste", beforeQueuePaste);
            winrt::check_hresult(queuePasteRequest.GetNamedString(L"hash") == L"q-a" ? S_OK : E_FAIL);
            currentStage = 342;
            auto labelState = winrt::Windows::Data::Json::JsonObject::Parse(LR"({"revision":51,"busy":false,"capacity":100,"undoHash":null,"items":[{"hash":"q-a","itemType":"File"},{"hash":"q-b","itemType":"Link","content":"https://example.com|||C:\\cover.png|||A page title"}]})");
            const auto labelPaths = winrt::Windows::Data::Json::JsonArray::Parse(LR"(["C:\\notes.md","C:\\report.pdf"])");
            labelState.GetNamedArray(L"items").GetObjectAt(0).Insert(L"content", winrt::Windows::Data::Json::JsonValue::CreateStringValue(labelPaths.Stringify()));
            auto pasteReply = queuePasteRequest;
            pasteReply.Insert(L"data", labelState); g_panel.queueView->Receive(pasteReply);
            const auto detailsAt = [&](std::uint32_t index) {
                return rows.Children().GetAt(index).as<Border>().Child().as<Grid>()
                    .Children().GetAt(0).as<Button>().Content().as<Grid>().Children().GetAt(1).as<StackPanel>().Children().GetAt(0).as<TextBlock>().Text();
            };
            winrt::check_hresult(detailsAt(0) == L"notes.md +1" && detailsAt(1) == L"https://example.com" ? S_OK : E_FAIL);
            currentStage = 343;
            const auto newMenu = rows.Children().GetAt(0).as<Border>().Child().as<Grid>()
                .Children().GetAt(0).as<Button>().ContextFlyout().as<MenuFlyout>();
            Automation::Peers::MenuFlyoutItemAutomationPeer movePeer{newMenu.Items().GetAt(1).as<MenuFlyoutItem>()};
            const auto beforeQueueMove = previewRequests.size();
            movePeer.GetPattern(Automation::Peers::PatternInterface::Invoke)
                .as<Automation::Provider::IInvokeProvider>().Invoke();
            co_await NextNativeFrame();
            auto reorderReply = requestAfter(L"queueReorder", beforeQueueMove);
            winrt::check_hresult(reorderReply.GetNamedArray(L"hashes").GetStringAt(0) == L"q-b" ? S_OK : E_FAIL);
            labelState.Insert(L"revision", winrt::Windows::Data::Json::JsonValue::CreateNumberValue(52));
            reorderReply.Insert(L"data", labelState); g_panel.queueView->Receive(reorderReply);
            SetQueueViewActive(false);
            currentStage = 35;
            vpaste::winui::DragRequestState lease;
            lease.id = 123;
            winrt::check_hresult(!lease.Accepts(122) && lease.Accepts(123) && lease.End() &&
                !lease.End() && !lease.Accepts(123) ? S_OK : E_FAIL);
            const std::vector<std::wstring> order{L"a", L"b", L"c", L"d"};
            winrt::check_hresult(vpaste::winui::QueueDropOrder(order, L"a", L"d", true) ==
                std::vector<std::wstring>{L"b", L"c", L"d", L"a"} &&
                vpaste::winui::QueueDropOrder(order, L"d", L"b", false) ==
                std::vector<std::wstring>{L"a", L"d", L"b", L"c"} &&
                vpaste::winui::QueueDropOrder(order, L"a", L"b", false) == order &&
                vpaste::winui::QueueDropOrder(order, L"b", L"a", true) == order &&
                vpaste::winui::QueueDropOrder(order, L"deleted", L"a", false) == order ? S_OK : E_FAIL);
            const std::vector<vpaste::winui::QueueRowMetric> metrics{{0, 66}, {66, 66}, {132, 66}, {198, 66}};
            winrt::check_hresult(vpaste::winui::QueuePointerOrder(order, metrics, L"a", 198) ==
                std::vector<std::wstring>{L"b", L"c", L"d", L"a"} &&
                vpaste::winui::QueuePointerOrder(order, metrics, L"d", -199) ==
                std::vector<std::wstring>{L"d", L"a", L"b", L"c"} &&
                vpaste::winui::QueuePointerOrder(order, metrics, L"d", -198) ==
                std::vector<std::wstring>{L"a", L"d", L"b", L"c"} &&
                vpaste::winui::QueuePointerOrder(order, metrics, L"b", 0) == order &&
                vpaste::winui::QueuePointerOrder(order, {}, L"b", 100) == order ? S_OK : E_FAIL);
            winrt::check_hresult(g_panel.rows[0].surface.CanDrag() ? S_OK : E_FAIL);
            ToggleQueueSelectionMode();
            winrt::check_hresult(!g_panel.rows[0].surface.CanDrag() ? S_OK : E_FAIL);
            ToggleQueueSelectionMode();
            currentStage = 36;
            using namespace winrt::Windows::ApplicationModel::DataTransfer;
            for (const auto type : {L"Text", L"TextFile", L"Color", L"Link", L"Image", L"File"}) {
                DataPackage announced;
                vpaste::winui::DeclareDragFormats(announced, type, true, [](DataProviderRequest const &) {});
                winrt::com_ptr<IDataObject> object;
                winrt::check_hresult(announced.as<IDataObjectProvider>()->GetDataObject(object.put()));
                FORMATETC expected{static_cast<CLIPFORMAT>(std::wstring_view{type} == L"Image" ||
                    std::wstring_view{type} == L"File" ? CF_HDROP : CF_UNICODETEXT),
                    nullptr, DVASPECT_CONTENT, -1, TYMED_HGLOBAL};
                const auto result = object->QueryGetData(&expected);
                std::fprintf(stderr, "WinUI drag declared format: type=%ls HRESULT=0x%08X\n", type, static_cast<unsigned>(result));
                winrt::check_hresult(result);
            }
            DataPackage richPackage;
            winrt::com_ptr<IDataObject> earlyRichData;
            winrt::check_hresult(richPackage.as<IDataObjectProvider>()->GetDataObject(earlyRichData.put()));
            co_await vpaste::winui::PopulateDragPackage(richPackage, winrt::Windows::Data::Json::JsonObject::Parse(
                LR"({"text":"Native 原文😀","html":"<b>Native 原文😀</b>","url":"","files":[]})"));
            winrt::check_hresult((co_await richPackage.GetView().GetTextAsync()) == L"Native 原文😀" &&
                std::wstring{co_await richPackage.GetView().GetHtmlFormatAsync()}.find(L"<b>") != std::wstring::npos &&
                richPackage.RequestedOperation() == DataPackageOperation::Copy ? S_OK : E_FAIL);
            co_await vpaste::winui::CardDragSource::TestDataProviders(richPackage, L"Text", true);
            FORMATETC unicodeText{CF_UNICODETEXT, nullptr, DVASPECT_CONTENT, -1, TYMED_HGLOBAL};
            const auto earlyRichResult = earlyRichData->QueryGetData(&unicodeText);
            std::fprintf(stderr, "WinUI drag early OLE text format: HRESULT=0x%08X\n", static_cast<unsigned>(earlyRichResult));
            winrt::check_hresult(earlyRichResult);
            STGMEDIUM textMedium{};
            winrt::check_hresult(earlyRichData->GetData(&unicodeText, &textMedium));
            const auto nativeText = static_cast<const wchar_t *>(GlobalLock(textMedium.hGlobal));
            const bool textMatches = nativeText && std::wstring_view{nativeText} == L"Native 原文😀";
            if (nativeText) GlobalUnlock(textMedium.hGlobal);
            ReleaseStgMedium(&textMedium);
            winrt::check_hresult(textMatches ? S_OK : E_FAIL);
            DataPackage linkPackage;
            co_await vpaste::winui::PopulateDragPackage(linkPackage, winrt::Windows::Data::Json::JsonObject::Parse(
                LR"({"text":"https://example.com/path","html":"<a href=\"https://example.com/path\">https://example.com/path</a>","url":"https://example.com/path","files":[]})"));
            winrt::check_hresult((co_await linkPackage.GetView().GetWebLinkAsync()).Host() == L"example.com" &&
                !linkPackage.GetView().Contains(StandardDataFormats::StorageItems()) &&
                !linkPackage.GetView().Contains(StandardDataFormats::Bitmap()) ? S_OK : E_FAIL);
            co_await vpaste::winui::CardDragSource::TestDataProviders(linkPackage, L"Link", false);
            currentStage = 37;
            struct DragFixtures {
                std::wstring first, second;
                ~DragFixtures() { if (!first.empty()) DeleteFileW(first.c_str()); if (!second.empty()) DeleteFileW(second.c_str()); }
            } dragFiles;
            wchar_t temporaryPath[MAX_PATH]{};
            winrt::check_bool(GetTempPathW(MAX_PATH, temporaryPath) > 0);
            GUID fixtureId{};
            winrt::check_hresult(CoCreateGuid(&fixtureId));
            const auto fixtureBase = std::wstring{temporaryPath} + L"vpaste-winui-drag-" +
                std::to_wstring(GetCurrentProcessId()) + L"-" + std::to_wstring(fixtureId.Data1);
            dragFiles.first = fixtureBase + L"-文件 #100%.txt";
            dragFiles.second = fixtureBase + L"-second.txt";
            for (const auto &path : {dragFiles.first, dragFiles.second}) {
                winrt::handle file{CreateFileW(path.c_str(), GENERIC_WRITE, FILE_SHARE_READ | FILE_SHARE_WRITE,
                    nullptr, CREATE_NEW, FILE_ATTRIBUTE_TEMPORARY, nullptr)};
                winrt::check_bool(static_cast<bool>(file));
            }
            winrt::Windows::Data::Json::JsonArray dragPaths;
            for (const auto &path : {dragFiles.first, dragFiles.second}) {
                winrt::Windows::Data::Json::JsonObject file;
                file.Insert(L"path", winrt::Windows::Data::Json::JsonValue::CreateStringValue(path));
                dragPaths.Append(file);
            }
            winrt::Windows::Data::Json::JsonObject filePayload;
            filePayload.Insert(L"files", dragPaths);
            DataPackage filePackage;
            winrt::com_ptr<IDataObject> earlyFileData;
            winrt::check_hresult(filePackage.as<IDataObjectProvider>()->GetDataObject(earlyFileData.put()));
            co_await vpaste::winui::PopulateDragPackage(filePackage, filePayload);
            co_await vpaste::winui::CardDragSource::TestDataProviders(filePackage, L"File", false);
            const auto storage = co_await filePackage.GetView().GetStorageItemsAsync();
            winrt::check_hresult(storage.Size() == 2 && storage.GetAt(0).Name() ==
                winrt::hstring{dragFiles.first.substr(dragFiles.first.find_last_of(L'\\') + 1)} &&
                !filePackage.GetView().Contains(StandardDataFormats::Text()) ? S_OK : E_FAIL);
            winrt::com_ptr<IDataObject> shellData;
            winrt::check_hresult(filePackage.as<IDataObjectProvider>()->GetDataObject(shellData.put()));
            FORMATETC shellIdList{static_cast<CLIPFORMAT>(RegisterClipboardFormatW(CFSTR_SHELLIDLIST)),
                nullptr, DVASPECT_CONTENT, -1, TYMED_HGLOBAL};
            FORMATETC fileDrop{CF_HDROP, nullptr, DVASPECT_CONTENT, -1, TYMED_HGLOBAL};
            std::fprintf(stderr, "WinUI drag formats: CF_HDROP=0x%08X ShellIDList=0x%08X\n",
                static_cast<unsigned>(shellData->QueryGetData(&fileDrop)),
                static_cast<unsigned>(shellData->QueryGetData(&shellIdList)));
            winrt::check_hresult(shellData->QueryGetData(&fileDrop));
            winrt::check_hresult(shellData->QueryGetData(&shellIdList));
            const auto earlyFileResult = earlyFileData->QueryGetData(&fileDrop);
            std::fprintf(stderr, "WinUI drag early OLE file format: HRESULT=0x%08X\n", static_cast<unsigned>(earlyFileResult));
            winrt::check_hresult(earlyFileResult);
            STGMEDIUM medium{};
            winrt::check_hresult(shellData->GetData(&fileDrop, &medium));
            struct DropMedium { STGMEDIUM &value; ~DropMedium() { ReleaseStgMedium(&value); } } dropMedium{medium};
            const auto drop = static_cast<HDROP>(medium.hGlobal);
            wchar_t droppedPath[32768]{};
            winrt::check_hresult(DragQueryFileW(drop, 0xFFFFFFFF, nullptr, 0) == 2 ? S_OK : E_FAIL);
            DragQueryFileW(drop, 0, droppedPath, static_cast<UINT>(std::size(droppedPath)));
            winrt::check_hresult(dragFiles.first == droppedPath ? S_OK : E_FAIL);
            DragQueryFileW(drop, 1, droppedPath, static_cast<UINT>(std::size(droppedPath)));
            winrt::check_hresult(dragFiles.second == droppedPath ? S_OK : E_FAIL);
            dragPaths.GetObjectAt(1).SetNamedValue(L"path", winrt::Windows::Data::Json::JsonValue::CreateStringValue(fixtureBase + L"-missing"));
            DataPackage missingPackage;
            bool missingRejected = false;
            try { co_await vpaste::winui::PopulateDragPackage(missingPackage, filePayload); }
            catch (const winrt::hresult_error &) { missingRejected = true; }
            winrt::check_hresult(missingRejected && !missingPackage.GetView().Contains(StandardDataFormats::StorageItems()) ? S_OK : E_FAIL);
            currentStage = 38;
            SetQueueViewActive(true);
            g_panel.queueView->SetState(winrt::Windows::Data::Json::JsonObject::Parse(LR"({"revision":60,"busy":false,"items":[{"hash":"a"},{"hash":"b"},{"hash":"c"}]})"));
            winrt::check_hresult(g_panel.queueView->TestBeginReorder(L"a") ? S_OK : E_FAIL);
            g_panel.queueView->SetState(winrt::Windows::Data::Json::JsonObject::Parse(LR"({"revision":61,"busy":false,"items":[{"hash":"a"},{"hash":"b"},{"hash":"c"},{"hash":"new"}]})"));
            winrt::check_hresult(rows.Children().Size() == 3 ? S_OK : E_FAIL);
            g_panel.queueView->TestDropReorder(L"c", true);
            const auto reordered = requestAt(previewRequests.size() - 1);
            winrt::check_hresult(reordered.GetNamedString(L"op") == L"queueReorder" &&
                reordered.GetNamedArray(L"hashes").Size() == 4 &&
                reordered.GetNamedArray(L"hashes").GetStringAt(2) == L"a" &&
                reordered.GetNamedArray(L"hashes").GetStringAt(3) == L"new" ? S_OK : E_FAIL);
            auto dragReply = reordered;
            dragReply.Insert(L"data", winrt::Windows::Data::Json::JsonObject::Parse(LR"({"revision":62,"busy":false,"items":[{"hash":"b"},{"hash":"c"},{"hash":"a"},{"hash":"new"}]})"));
            winrt::check_hresult(g_panel.queueView->Receive(dragReply) ? S_OK : E_FAIL);
            winrt::check_hresult(g_panel.queueView->TestBeginReorder(L"a") ? S_OK : E_FAIL);
            g_panel.queueView->SetState(winrt::Windows::Data::Json::JsonObject::Parse(LR"({"revision":63,"busy":false,"items":[{"hash":"b"},{"hash":"c"},{"hash":"new"}]})"));
            g_panel.queueView->TestDropReorder(L"b", false);
            winrt::check_hresult(rows.Children().Size() == 3 &&
                requestAt(previewRequests.size() - 1).GetNamedString(L"op") == L"dragEnd" ? S_OK : E_FAIL);
            winrt::check_hresult(g_panel.queueView->TestBeginReorder(L"b") ? S_OK : E_FAIL);
            g_panel.queueView->SetState(winrt::Windows::Data::Json::JsonObject::Parse(LR"({"revision":64,"busy":false,"items":[{"hash":"b"},{"hash":"c"},{"hash":"new"},{"hash":"newer"}]})"));
            g_panel.queueView->CancelDrag();
            winrt::check_hresult(rows.Children().Size() == 4 &&
                requestAt(previewRequests.size() - 1).GetNamedString(L"op") == L"dragEnd" ? S_OK : E_FAIL);
            currentStage = 39;
            capacityState.SetNamedValue(L"revision", winrt::Windows::Data::Json::JsonValue::CreateNumberValue(70));
            g_panel.queueView->SetState(capacityState);
            co_await NextNativeFrame();
            winrt::check_hresult(list.ScrollableHeight() > 0 &&
                g_panel.queueView->TestBeginReorder(L"queue-capacity-0") ? S_OK : E_FAIL);
            winrt::handle scrolledEvent{CreateEventW(nullptr, true, false, nullptr)};
            winrt::check_bool(static_cast<bool>(scrolledEvent));
            const auto scrollApartment = winrt::apartment_context{};
            auto scrollChanged = list.ViewChanged(winrt::auto_revoke,
                [event = scrolledEvent.get(), scroll = list](auto const &, auto const &args) {
                    if (!args.IsIntermediate() && scroll.VerticalOffset() > 0) SetEvent(event);
                });
            g_panel.queueView->TestDragScroll(1);
            const bool scrolled = co_await winrt::resume_on_signal(scrolledEvent.get(), std::chrono::seconds(2));
            co_await scrollApartment;
            scrollChanged.revoke();
            winrt::check_hresult(scrolled && list.VerticalOffset() > 0 ? S_OK : E_FAIL);
            g_panel.queueView->CancelDrag();
            const auto stoppedOffset = list.VerticalOffset();
            for (int frame = 0; frame < 6; ++frame) co_await NextNativeFrame();
            winrt::check_hresult(list.VerticalOffset() == stoppedOffset && rows.Children().Size() == 100 ? S_OK : E_FAIL);
            SetQueueViewActive(false);
            currentStage = 41;
            {
                using namespace winrt::Windows::Data::Json;
                const auto filterTabs = JsonArray::Parse(LR"([{"id":"design","name":"设计素材","filter":{"itemType":"Image"}},{"id":"code","name":"Code","filter":{}}])");
                ApplyFilters(filterTabs);
                winrt::check_hresult(g_customFilters.size() == 2 && DynamicTab(L"design") && DynamicTab(L"code") ? S_OK : E_FAIL);
                g_panel.customTabs.SelectedItem(DynamicTab(L"design"));
                winrt::check_hresult(g_selectedFilterId == L"design" &&
                    requestAt(previewRequests.size() - 1).GetNamedString(L"filter") == L"custom:design" ? S_OK : E_FAIL);
                (void)SendRequest(L"queryMore");
                winrt::check_hresult(requestAt(previewRequests.size() - 1).GetNamedString(L"filter") == L"custom:design" ? S_OK : E_FAIL);
                g_panel.filter.SelectedItem(g_panel.filter.Items().GetAt(g_panel.filter.Items().Size() - 1));
                NavigatePreview(1, true);
                winrt::check_hresult(g_selectedFilterId == L"design" ? S_OK : E_FAIL);
                NavigatePreview(-1, true);
                winrt::check_hresult(g_selectedFilterId.empty() && FilterIndex() == 1 ? S_OK : E_FAIL);
                g_panel.filter.SelectedItem(g_panel.filter.Items().GetAt(0));
                winrt::check_hresult(g_selectedFilterId.empty() && !g_panel.customTabs.SelectedItem() ? S_OK : E_FAIL);
                ApplyFilters(JsonArray{});
                currentStage = 42;
                std::vector<JsonObject> editorRequests;
                int savedCount = 0;
                vpaste::winui::FilterEditor editor{
                    [&](const std::wstring &op, JsonObject payload) {
                        payload.Insert(L"op", JsonValue::CreateStringValue(op));
                        payload.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(editorRequests.size() + 1)));
                        editorRequests.push_back(payload);
                        return static_cast<std::uint64_t>(editorRequests.size());
                    },
                    [&](const JsonArray &items) { winrt::check_hresult(items.Size() == 1 ? S_OK : E_FAIL); ++savedCount; }};
                const auto draft = JsonObject::Parse(LR"({"id":"design","name":"设计素材","filter":{"itemType":"Image","appSources":["Saved but absent"],"favorite":"yes"}})");
                auto editorRoot = editor.TestLoad(draft);
                editor.Receive(JsonObject::Parse(LR"({"id":1,"op":"filterSources","data":{"sources":[{"source":"Code","icon_path":""}]}})"));
                editor.TestName(L"Keep this draft"); editor.TestSave(); editor.TestSave();
                winrt::check_hresult(editorRequests.size() == 2 && editorRequests.back().GetNamedString(L"op") == L"filtersSave" &&
                    editorRequests.back().GetNamedObject(L"tab").GetNamedObject(L"filter").GetNamedArray(L"appSources").GetStringAt(0) == L"Saved but absent" ? S_OK : E_FAIL);
                editor.Receive(JsonObject::Parse(LR"({"id":999,"op":"filtersSave","data":{"items":[]}})"));
                winrt::check_hresult(savedCount == 0 ? S_OK : E_FAIL);
                editor.Receive(JsonObject::Parse(LR"({"id":2,"op":"filtersSave","error":"Synthetic storage failure"})"));
                winrt::check_hresult(editor.TestName() == L"Keep this draft" && savedCount == 0 ? S_OK : E_FAIL);
                editor.TestSave();
                editor.Receive(JsonObject::Parse(LR"({"id":3,"op":"filtersSave","data":{"items":[{"id":"design","name":"Saved"}]}})"));
                winrt::check_hresult(savedCount == 1 ? S_OK : E_FAIL);
            }
            co_await CheckNameEmojiPalette(previewRequests, currentStage);
            currentStage = 46;
            {
                using namespace vpaste::winui;
                using namespace winrt::Windows::Data::Json;
                const auto invoke = [](FrameworkElement const &item) {
                    Automation::Peers::FrameworkElementAutomationPeer::CreatePeerForElement(item)
                        .GetPattern(Automation::Peers::PatternInterface::Invoke)
                        .as<Automation::Provider::IInvokeProvider>().Invoke();
                };
                const auto find = FindCardMenuCommand;
                const LanguageScope language;
                UseLanguage(true);
                // SendCardAction rejects targets outside the current history view.
                RequestHistory();
                auto actionRows = JsonObject::Parse(LR"({"op":"query","data":{"items":[{"hash":"plain-fixture","itemType":"Text"},{"hash":"color-fixture","itemType":"Color"}]}})");
                actionRows.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(g_latestHistoryRequestId)));
                ApplyResponse(winrt::to_string(actionRows.Stringify()));
                for (auto const *type : {L"Text", L"TextFile", L"Link"}) {
                    MenuFlyout menu;
                    Grid shortcuts;
                    AppendCardActions(menu, shortcuts, L"plain-fixture", type, SendCardAction, L"Shift+Enter");
                    menu.Items().Append(MakeCardShortcutRow(shortcuts, MenuFlyoutItem{}));
                    winrt::check_hresult(!find(menu, L"Copy as plain text") && find(menu, L"Paste as plain text") &&
                        !find(menu, L"Export image…") ? S_OK : E_FAIL);
                    menu.ShowAt(g_panel.searchButton); co_await NextNativeFrame();
                    invoke(find(menu, L"Paste as plain text")); co_await NextNativeFrame();
                    winrt::check_hresult(requestAt(previewRequests.size() - 1).GetNamedString(L"op") == L"pastePlain" &&
                        requestAt(previewRequests.size() - 1).GetNamedString(L"hash") == L"plain-fixture" ? S_OK : E_FAIL);
                    menu.Hide();
                }
                MenuFlyout files;
                Grid fileShortcuts;
                const auto fileMenu = AppendCardActions(files, fileShortcuts, L"file-fixture", L"File", SendCardAction, {});
                files.Items().Append(MakeCardShortcutRow(fileShortcuts, MenuFlyoutItem{}));
                winrt::check_hresult(find(files, L"Open containing folder") && find(files, L"Copy containing folder") &&
                    !find(files, L"Paste as plain text") && fileMenu.exportImage.Visibility() == Visibility::Collapsed &&
                    !ToolTipService::GetToolTip(fileMenu.exportImage) ? S_OK : E_FAIL);
                UpdateCardActions(files, fileMenu, JsonObject::Parse(LR"({"canExportImage":true})"), L"file-fixture", SendCardAction);
                winrt::check_hresult(fileMenu.exportImage.Visibility() == Visibility::Visible ? S_OK : E_FAIL);
                MenuFlyout image;
                const auto imageMenu = AppendCardActions(image, Grid{}, L"image-fixture", L"Image", SendCardAction, {});
                image.Items().Append(MakeImageTextAction(image, L"image-fixture", SendCardAction));
                const auto recognize = find(image, L"Recognize text in image");
                winrt::check_hresult(recognize && CardCommandIcon(recognize).try_as<PathIcon>() && find(image, L"Export image…") &&
                    !find(image, L"Open containing folder") && !imageMenu.exportImage.IsEnabled() &&
                    !ToolTipService::GetToolTip(imageMenu.exportImage) ? S_OK : E_FAIL);
                MenuFlyout colors;
                const auto colorMenu = AppendCardActions(colors, Grid{}, L"color-fixture", L"Color", SendCardAction, {});
                winrt::check_hresult(!colorMenu.colors.IsEnabled() && !ToolTipService::GetToolTip(colorMenu.colors) ? S_OK : E_FAIL);
                UpdateCardActions(colors, colorMenu, JsonObject::Parse(LR"JSON({"colorFormats":[{"format":"HEX","value":"#0B86FF"},{"format":"RGB","value":"rgb(11, 134, 255)"},{"format":"HSL","value":"hsl(210, 100%, 52%)"}]})JSON"), L"color-fixture", SendCardAction);
                const auto formats = colorMenu.colors.Items();
                winrt::check_hresult(formats.Size() == 3 && colorMenu.colors.IsEnabled() ? S_OK : E_FAIL);
                colors.ShowAt(g_panel.searchButton); co_await NextNativeFrame();
                ExpandCardMenuBranch(colorMenu.colors);
                co_await NextNativeFrame();
                invoke(formats.GetAt(1)); co_await NextNativeFrame();
                const auto colorRequest = requestAt(previewRequests.size() - 1);
                winrt::check_hresult(colorRequest.GetNamedString(L"op") == L"copyColor" &&
                    colorRequest.GetNamedString(L"argument") == L"RGB" && colorRequest.GetNamedString(L"hash") == L"color-fixture" ? S_OK : E_FAIL);
                colors.Hide();
            }
            currentStage = 47;
            {
                using namespace vpaste::winui;
                using namespace winrt::Windows::Data::Json;
                struct ExportRequest { std::uint64_t id; std::wstring op, hash, argument; };
                std::vector<ExportRequest> sent;
                unsigned chooserCalls = 0, errors = 0;
                std::uint64_t next = 0;
                ImageExport exporter{g_panel.window, [&](auto const &op, auto const &hash, auto const &argument) {
                    sent.push_back({++next, op, hash, argument}); return next;
                }, [&](auto const &, bool error) { if (error) ++errors; }};
                const auto prepared = [&](std::uint64_t id) {
                    JsonObject response; response.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(id)));
                    response.Insert(L"op", JsonValue::CreateStringValue(L"exportPrepare"));
                    response.Insert(L"data", JsonObject::Parse(LR"({"fileName":"vpaste-image-test.png"})")); return response;
                };
                exporter.SetTestChooser([&](auto const &) -> std::optional<std::wstring> { ++chooserCalls; return std::nullopt; });
                exporter.Start(L"image-a"); const auto first = sent.back().id;
                exporter.Start(L"image-b"); winrt::check_hresult(sent.size() == 1 ? S_OK : E_FAIL);
                exporter.Receive(prepared(first + 1)); winrt::check_hresult(chooserCalls == 0 ? S_OK : E_FAIL);
                exporter.Receive(prepared(first));
                winrt::check_hresult(!exporter.Active() && chooserCalls == 1 && sent.size() == 3 &&
                    sent[1].op == L"modalBegin" && sent[2].op == L"modalEnd" ? S_OK : E_FAIL);
                exporter.SetTestChooser([&](auto const &) -> std::optional<std::wstring> { ++chooserCalls; return L"C:\\export\\图 #1.webp"; });
                exporter.Start(L"image-a"); exporter.Receive(prepared(sent.back().id));
                winrt::check_hresult(exporter.Active() && sent.back().op == L"exportImage" &&
                    sent.back().hash == L"image-a" && sent.back().argument == L"C:\\export\\图 #1.webp" ? S_OK : E_FAIL);
                JsonObject failure; failure.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(sent.back().id)));
                failure.Insert(L"op", JsonValue::CreateStringValue(L"exportImage")); failure.Insert(L"error", JsonValue::CreateStringValue(L"Synthetic failure"));
                exporter.Receive(failure); winrt::check_hresult(!exporter.Active() && errors == 1 ? S_OK : E_FAIL);
                exporter.SetTestChooser([&](auto const &) -> std::optional<std::wstring> { exporter.Cancel(); return L"C:\\must-not-write.png"; });
                exporter.Start(L"image-a"); exporter.Receive(prepared(sent.back().id));
                winrt::check_hresult(!exporter.Active() && sent.back().op == L"modalEnd" ? S_OK : E_FAIL);
                exporter.Start(L"image-a"); const auto cancelled = sent.back().id; exporter.Cancel();
                const auto count = sent.size(); exporter.Receive(prepared(cancelled));
                winrt::check_hresult(sent.size() == count ? S_OK : E_FAIL);
            }
            currentStage = 48;
            {
                using namespace winrt::Windows::Data::Json;
                const auto pasteCount = [&] {
                    return std::count_if(previewRequests.begin(), previewRequests.end(), [](auto const &bytes) {
                        return JsonObject::Parse(winrt::to_hstring(bytes)).GetNamedString(L"op") == L"paste";
                    });
                };
                const auto queryResult = [&](std::uint64_t id, const wchar_t *hash) {
                    JsonObject item; item.Insert(L"hash", JsonValue::CreateStringValue(hash));
                    item.Insert(L"itemType", JsonValue::CreateStringValue(L"Text"));
                    JsonArray items; items.Append(item);
                    JsonObject data; data.Insert(L"items", items); data.Insert(L"hasMore", JsonValue::CreateBooleanValue(false));
                    JsonObject response; response.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(id)));
                    response.Insert(L"op", JsonValue::CreateStringValue(L"query")); response.Insert(L"data", data);
                    ApplyResponse(winrt::to_string(response.Stringify()));
                };
                const auto before = pasteCount();
                currentStage = 481;
                g_panel.search.Text(L"first search"); SubmitSearch();
                const auto firstId = g_latestQueryId;
                winrt::check_hresult(g_searchSubmitRequestId == firstId && pasteCount() == before ? S_OK : E_FAIL);
                g_panel.search.Text(L"new search");
                currentStage = 482;
                queryResult(firstId, L"old-result");
                winrt::check_hresult(pasteCount() == before && g_searchSubmitRequestId == 0 ? S_OK : E_FAIL);
                SubmitSearch(); const auto currentId = g_latestQueryId;
                SubmitSearch();
                currentStage = 483;
                queryResult(currentId, L"new-result");
                winrt::check_hresult(pasteCount() == before + 1 &&
                    requestAt(previewRequests.size() - 1).GetNamedString(L"hash") == L"new-result" &&
                    g_searchSubmitRequestId == 0 ? S_OK : E_FAIL);
                g_panel.search.Text(L"cancelled search"); SubmitSearch();
                SetVisible(false); queryResult(g_latestQueryId, L"do-not-paste");
                currentStage = 484;
                winrt::check_hresult(pasteCount() == before + 1 && g_searchSubmitRequestId == 0 ? S_OK : E_FAIL);
                SetVisible(true);
                g_panel.search.Text(L"failed search"); SubmitSearch();
                JsonObject failure; failure.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(g_latestQueryId)));
                failure.Insert(L"op", JsonValue::CreateStringValue(L"query")); failure.Insert(L"error", JsonValue::CreateStringValue(L"Synthetic query failure"));
                ApplyResponse(winrt::to_string(failure.Stringify()));
                currentStage = 485;
                winrt::check_hresult(pasteCount() == before + 1 && g_searchSubmitRequestId == 0 ? S_OK : E_FAIL);
                g_panel.search.Text(L""); g_searchTimer.Stop();
            }
            currentStage = 49;
            {
                using namespace winrt::Windows::Data::Json;
                auto response = JsonObject::Parse(LR"({"op":"query","data":{"items":[{"hash":"menu-key-test","itemType":"Text"}],"hasMore":false}})");
                RequestHistory();
                response.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(g_latestQueryId)));
                ApplyResponse(winrt::to_string(response.Stringify()));
                co_await NextNativeFrame();
                winrt::check_hresult(!g_panel.rows[0].contextMenu ? S_OK : E_FAIL);
                winrt::check_hresult(OpenSelectedCardMenu() ? S_OK : E_FAIL);
                const auto menu = g_panel.rows[0].contextMenu;
                co_await NextNativeFrame();
                winrt::check_hresult(menu && menu.IsOpen() ? S_OK : E_FAIL);
                menu.Hide();
                ToggleQueueSelectionMode();
                winrt::check_hresult(!OpenSelectedCardMenu() ? S_OK : E_FAIL);
                ToggleQueueSelectionMode();
            }
            currentStage = 50;
            {
                using namespace vpaste::winui;
                const auto chord = ParseKeyBinding(L"Control+Shift+V");
                winrt::check_hresult(chord.key == 'V' && chord.control && chord.shift && !chord.alt && !chord.meta ? S_OK : E_FAIL);
                winrt::check_hresult(ParseKeyBinding(L"Cmd+Return").meta && ParseKeyBinding(L"ctrl+F12").key == VK_F12 &&
                    ParseKeyBinding(L"Invalid+V").key == 0 && ParseKeyBinding(L"Ctrl+").key == 0 &&
                    ShortcutLabel(L"Control+Shift+V") == L"Ctrl+Shift+V" ? S_OK : E_FAIL);
                PanelBehavior behavior;
                const auto expect = [&](MainKeyInput input, MainKeyAction action, int index = -1) {
                    const auto result = ResolveMainKey(behavior, input);
                    winrt::check_hresult(result.action == action && result.index == index ? S_OK : E_FAIL);
                };
                expect({.key='P'}, MainKeyAction::TogglePin);
                expect({.key='P', .area=InputArea::Search}, MainKeyAction::None);
                expect({.key='P', .composing=true}, MainKeyAction::None);
                expect({.key='P', .repeated=true}, MainKeyAction::Ignore);
                expect({.key=VK_MENU, .alt=true}, MainKeyAction::ShowHints);
                expect({.key='1', .alt=true}, MainKeyAction::QuickItem, 0);
                expect({.key='9', .alt=true, .area=InputArea::Search}, MainKeyAction::QuickItem, 8);
                expect({.key='2', .alt=true, .repeated=true}, MainKeyAction::Ignore);
                // Numpad Alt codes belong to Windows text entry, not quick paste.
                expect({.key=VK_NUMPAD1, .alt=true}, MainKeyAction::None);
                expect({.key='A', .alt=true}, MainKeyAction::QuickAll);
                expect({.key='F', .alt=true}, MainKeyAction::QuickFavorite);
                expect({.key=VK_TAB}, MainKeyAction::NextCard);
                expect({.key=VK_TAB, .shift=true}, MainKeyAction::PreviousCard);
                expect({.key=VK_TAB, .control=true, .area=InputArea::Search}, MainKeyAction::NextCategory);
                expect({.key=VK_TAB, .control=true, .shift=true}, MainKeyAction::PreviousCategory);
                expect({.key=VK_RETURN, .shift=true}, MainKeyAction::PastePlain);
                expect({.key=VK_RETURN, .shift=true, .repeated=true}, MainKeyAction::Ignore);
                expect({.key=VK_RETURN, .shift=true, .area=InputArea::Search}, MainKeyAction::SearchPastePlain);
                expect({.key=VK_RETURN, .area=InputArea::Search}, MainKeyAction::SearchPaste);
                expect({.key=VK_ESCAPE, .area=InputArea::Search, .searchHasText=true}, MainKeyAction::ClearSearch);
                expect({.key=VK_ESCAPE, .area=InputArea::Search}, MainKeyAction::CloseSearch);
                expect({.key=VK_RETURN, .shift=true, .blocked=true}, MainKeyAction::None);
                expect({.key=VK_RETURN, .shift=true, .composing=true}, MainKeyAction::None);
                expect({.key=VK_RETURN, .shift=true, .area=InputArea::Other}, MainKeyAction::None);
                expect({.key='1', .alt=true, .area=InputArea::Other}, MainKeyAction::QuickItem, 0);
                expect({.key='A', .alt=true, .area=InputArea::Other}, MainKeyAction::QuickAll);
                expect({.key='F', .alt=true, .area=InputArea::Other}, MainKeyAction::QuickFavorite);
                expect({.key='F', .alt=true, .blocked=true, .area=InputArea::Other}, MainKeyAction::None);
                expect({.key=VK_TAB, .alt=true}, MainKeyAction::None);
                behavior.quickInput = false; behavior.tabSelection = false;
                expect({.key='1', .alt=true}, MainKeyAction::None);
                expect({.key=VK_TAB}, MainKeyAction::None);
                behavior.plainBinding = ParseKeyBinding(L"Control+Shift+V");
                expect({.key=VK_RETURN, .shift=true}, MainKeyAction::None);
                expect({.key='V', .control=true, .shift=true}, MainKeyAction::PastePlain);
                expect({.key='V', .control=true}, MainKeyAction::None);
                expect({.key='V', .control=true, .shift=true, .meta=true}, MainKeyAction::None);
            }
            currentStage = 51;
            {
                using namespace vpaste::winui;
                using namespace winrt::Windows::Data::Json;
                const auto oldBehavior = g_behavior;
                const auto setBehavior = [&](std::string const &bytes) {
                    winrt::check_hresult(vpaste_winui_set_behavior(reinterpret_cast<const std::uint8_t *>(bytes.data()), bytes.size()));
                };
                const auto rows = [&](const wchar_t *prefix, int count) {
                    JsonArray items;
                    for (int i = 0; i < count; ++i) {
                        JsonObject item; item.Insert(L"hash", JsonValue::CreateStringValue(prefix + std::to_wstring(i)));
                        item.Insert(L"itemType", JsonValue::CreateStringValue(L"Text")); items.Append(item);
                    }
                    JsonObject data; data.Insert(L"items", items); data.Insert(L"hasMore", JsonValue::CreateBooleanValue(false));
                    if (!g_historyLoading || g_historyView.requestedQuery != CurrentHistoryQuery()) RequestHistory();
                    JsonObject response; response.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(g_latestQueryId)));
                    response.Insert(L"op", JsonValue::CreateStringValue(L"query")); response.Insert(L"data", data);
                    ApplyResponse(winrt::to_string(response.Stringify()));
                };
                setBehavior(R"({"quickInput":true,"tabSelection":true,"plainShortcut":"Shift+Enter"})");
                rows(L"keyboard-", 12);
                (void)EnsureCardContextMenu(g_panel.rows[0], g_hashes[0]);
                winrt::check_hresult(MainInputArea(g_panel.search) == InputArea::Search &&
                    MainInputArea(g_panel.rows[0].favoriteButton) == InputArea::Other &&
                    !NativeControlOwnsKeys(g_panel.search) ? S_OK : E_FAIL);
                winrt::check_hresult(HandleMainKey({.key=VK_MENU, .alt=true}) ? S_OK : E_FAIL);
                for (std::size_t i = 0; i < g_panel.rows.size(); ++i) {
                    winrt::check_hresult(g_panel.rows[i].shortcutHint.Visibility() == (i < 9 ? Visibility::Visible : Visibility::Collapsed) &&
                        !g_panel.rows[i].shortcutHint.IsHitTestVisible() ? S_OK : E_FAIL);
                }
                co_await NextNativeFrame();
                const auto categoryHint = [](std::uint32_t index) {
                    const auto tab = g_panel.filter.Items().GetAt(index);
                    const auto root = Media::VisualTreeHelper::GetChild(tab, 0).as<Grid>();
                    for (const auto &child : root.Children())
                        if (Automation::AutomationProperties::GetAutomationId(child) == L"category-shortcut-hint") return child.as<Border>();
                    throw winrt::hresult_error(E_FAIL, L"Missing loaded category shortcut hint");
                };
                for (std::uint32_t index = 0; index < 2; ++index) {
                    const auto hint = categoryHint(index);
                    winrt::check_hresult(hint.Visibility() == Visibility::Visible && !hint.IsHitTestVisible() &&
                        hint.Child().as<TextBlock>().Text() == (index == 0 ? L"A" : L"F") ? S_OK : E_FAIL);
                }
                WindowProc(g_panel.window, WM_ACTIVATE, WA_INACTIVE, 0);
                winrt::check_hresult(!g_altHints && g_panel.rows[0].shortcutHint.Visibility() == Visibility::Collapsed ? S_OK : E_FAIL);
                winrt::check_hresult(categoryHint(0).Visibility() == Visibility::Collapsed &&
                    categoryHint(1).Visibility() == Visibility::Collapsed ? S_OK : E_FAIL);
                HandleMainKey({.key='F', .alt=true, .area=InputArea::Other});
                winrt::check_hresult(FilterIndex() == 1 ? S_OK : E_FAIL);
                HandleMainKey({.key='A', .alt=true, .area=InputArea::Other});
                winrt::check_hresult(FilterIndex() == 0 ? S_OK : E_FAIL);
                rows(L"keyboard-", 12); // Complete the newly requested category before quick paste.
                g_panel.history.SelectedIndex(0);
                HandleMainKey({.key=VK_TAB}); winrt::check_hresult(g_panel.history.SelectedIndex() == 1 ? S_OK : E_FAIL);
                HandleMainKey({.key=VK_TAB, .shift=true}); winrt::check_hresult(g_panel.history.SelectedIndex() == 0 ? S_OK : E_FAIL);
                HandleMainKey({.key='9', .alt=true});
                auto last = requestAt(previewRequests.size() - 1);
                winrt::check_hresult(last.GetNamedString(L"op") == L"quickPaste" && last.GetNamedString(L"hash") == L"keyboard-8" &&
                    last.GetNamedString(L"argument") == L"9" ? S_OK : E_FAIL);
                setBehavior(R"({"quickInput":false,"tabSelection":false,"plainShortcut":"Control+Shift+V"})");
                const auto beforeDisabled = previewRequests.size();
                winrt::check_hresult(!HandleMainKey({.key='1', .alt=true}) && !HandleMainKey({.key=VK_TAB}) &&
                    previewRequests.size() == beforeDisabled && !g_altHints &&
                    winrt::unbox_value<winrt::hstring>(ToolTipService::GetToolTip(g_panel.rows[0].menu.pastePlain))
                        .ends_with(L" (Ctrl+Shift+V)") ? S_OK : E_FAIL);
                HandleMainKey({.key='V', .control=true, .shift=true});
                winrt::check_hresult(requestAt(previewRequests.size() - 1).GetNamedString(L"op") == L"pastePlain" ? S_OK : E_FAIL);
                const std::string invalid = R"({"quickInput":"wrong type"})";
                winrt::check_hresult(vpaste_winui_set_behavior(reinterpret_cast<const std::uint8_t *>(invalid.data()), invalid.size()) < 0 &&
                    !g_behavior.quickInput && g_behavior.plainShortcut == L"Control+Shift+V" ? S_OK : E_FAIL);
                currentStage = 52;
                setBehavior(R"({"quickInput":true,"tabSelection":true})");
                ToggleQueueSelectionMode(); const auto beforeQueue = previewRequests.size();
                winrt::check_hresult(!g_panel.history.IsMultiSelectCheckBoxEnabled() ? S_OK : E_FAIL);
                HandleMainKey({.key='2', .alt=true});
                winrt::check_hresult(g_queueSelectedHashes == std::vector<std::wstring>{L"keyboard-1"} &&
                    previewRequests.size() == beforeQueue ? S_OK : E_FAIL);
                HandleMainKey({.key='2', .alt=true});
                winrt::check_hresult(g_queueSelectedHashes.empty() && previewRequests.size() == beforeQueue ? S_OK : E_FAIL);
                ToggleQueueSelectionMode();
                SelectBuiltinCategory(0, false);
                g_selectedTagName = L"Work"; g_selectedTagId = 1;
                HandleMainKey({.key='A', .alt=true});
                winrt::check_hresult(FilterIndex() == 0 && g_selectedTagName.empty() && g_selectedTagId == 0 ? S_OK : E_FAIL);
                HandleMainKey({.key=VK_TAB, .control=true, .area=InputArea::Search});
                winrt::check_hresult(FilterIndex() == 1 ? S_OK : E_FAIL);
                HandleMainKey({.key=VK_TAB, .control=true, .shift=true, .area=InputArea::Search});
                winrt::check_hresult(FilterIndex() == 0 ? S_OK : E_FAIL);
                currentStage = 53;
                rows(L"search-", 12); g_panel.history.SelectedIndex(4);
                g_panel.search.Visibility(Visibility::Visible);
                g_panel.search.Text(L"fresh search");
                HandleMainKey({.key=VK_RETURN, .shift=true, .area=InputArea::Search});
                winrt::check_hresult(g_searchSubmitRequestId == g_latestQueryId ? S_OK : E_FAIL);
                rows(L"search-", 12);
                last = requestAt(previewRequests.size() - 1);
                winrt::check_hresult(last.GetNamedString(L"op") == L"pastePlain" && last.GetNamedString(L"hash") == L"search-0" ? S_OK : E_FAIL);
                g_panel.search.Text(L"quick filtered");
                HandleMainKey({.key='3', .alt=true, .area=InputArea::Search});
                rows(L"filtered-", 12); last = requestAt(previewRequests.size() - 1);
                winrt::check_hresult(last.GetNamedString(L"op") == L"quickPaste" && last.GetNamedString(L"hash") == L"filtered-2" &&
                    last.GetNamedString(L"argument") == L"3" ? S_OK : E_FAIL);
                g_panel.search.Text(L"cancel with config"); HandleMainKey({.key=VK_RETURN, .area=InputArea::Search});
                setBehavior(R"({"plainShortcut":"Control+Shift+V"})");
                winrt::check_hresult(g_searchSubmitRequestId == 0 ? S_OK : E_FAIL);
                HandleMainKey({.key=VK_ESCAPE, .area=InputArea::Search, .searchHasText=true});
                winrt::check_hresult(g_panel.search.Text().empty() && g_panel.search.Visibility() == Visibility::Visible ? S_OK : E_FAIL);
                HandleMainKey({.key=VK_ESCAPE, .area=InputArea::Search});
                winrt::check_hresult(g_panel.search.Visibility() == Visibility::Collapsed ? S_OK : E_FAIL);
                g_searchTimer.Stop();
                currentStage = 54;
                for (const bool retainSearch : {false, true}) for (const bool retainCategory : {false, true}) {
                    JsonObject behavior; behavior.Insert(L"retainSearch", JsonValue::CreateBooleanValue(retainSearch));
                    behavior.Insert(L"retainCategory", JsonValue::CreateBooleanValue(retainCategory));
                    setBehavior(winrt::to_string(behavior.Stringify()));
                    g_panel.search.Text(L"remember query"); SelectBuiltinCategory(4, false);
                    g_selectedTagName = L"Work"; g_selectedTagId = 1;
                    SetVisible(false); SetVisible(true);
                    winrt::check_hresult(g_panel.search.Text() == (retainSearch ? L"remember query" : L"") &&
                        FilterIndex() == (retainCategory ? 4 : 0) && g_selectedTagName == (retainCategory ? L"Work" : L"") ? S_OK : E_FAIL);
                }
                currentStage = 55;
                setBehavior("{}");
                g_panel.search.Text(L"keep during management"); SelectBuiltinCategory(4, false);
                SetVisible(true);
                winrt::check_hresult(g_panel.search.Text() == L"keep during management" && FilterIndex() == 4 ? S_OK : E_FAIL);
                SetQueueViewActive(true); SetQueueViewActive(false);
                winrt::check_hresult(g_panel.search.Text() == L"keep during management" && FilterIndex() == 4 ? S_OK : E_FAIL);
                SetTagManagerActive(true); SetTagManagerActive(false);
                winrt::check_hresult(g_panel.search.Text() == L"keep during management" && FilterIndex() == 4 ? S_OK : E_FAIL);
                g_panel.search.Text(L""); g_searchTimer.Stop(); SelectBuiltinCategory(0, false);
                currentStage = 56;
                rows(L"refresh-", 12); g_panel.history.SelectedIndex(5);
                RequestHistory();
                HandleMainKey({.key=VK_RETURN, .shift=true});
                winrt::check_hresult(g_searchSubmitRequestId == g_latestQueryId ? S_OK : E_FAIL);
                rows(L"refresh-", 12);
                last = requestAt(previewRequests.size() - 1);
                winrt::check_hresult(last.GetNamedString(L"op") == L"pastePlain" && last.GetNamedString(L"hash") == L"refresh-5" ? S_OK : E_FAIL);
                const auto beforeEnter = previewRequests.size();
                HandleMainKey({.key=VK_RETURN});
                HandleMainKey({.key=VK_RETURN, .repeated=true});
                winrt::check_hresult(previewRequests.size() == beforeEnter + 1 &&
                    requestAt(beforeEnter).GetNamedString(L"op") == L"paste" &&
                    requestAt(beforeEnter).GetNamedString(L"hash") == L"refresh-5" ? S_OK : E_FAIL);
                g_behavior = oldBehavior; ShowAltHints(false); UpdateShortcutLabels();
            }
            currentStage = 57;
            {
                using namespace vpaste::winui;
                winrt::check_hresult(ClampHistoryOffset(1250, 900) == 900 && ClampHistoryOffset(-10, 900) == 0 &&
                    ClampHistoryOffset(125, 900) == 125 && ClampHistoryOffset(125, 0) == 0 ? S_OK : E_FAIL);
                winrt::check_hresult(!NearHistoryEnd(0, 8000, 1000) && NearHistoryEnd(7600, 8000, 1000) &&
                    !NearHistoryEnd(0, 0, 0) && HistoryPageStep(980, 236) == 4 && HistoryPageStep(100, 236) == 1 ? S_OK : E_FAIL);
                PanelBehavior behavior;
                for (auto const &[key, action] : {std::pair{VK_HOME, MainKeyAction::FirstCard}, {VK_END, MainKeyAction::LastCard},
                    {VK_NEXT, MainKeyAction::NextPage}, {VK_PRIOR, MainKeyAction::PreviousPage}}) {
                    MainKeyInput input; input.key = key;
                    winrt::check_hresult(ResolveMainKey(behavior, input).action == action ? S_OK : E_FAIL);
                    input.area = InputArea::Search;
                    winrt::check_hresult(ResolveMainKey(behavior, input).action == MainKeyAction::None ? S_OK : E_FAIL);
                }
                for (const auto key : {VK_APPS, VK_F10}) {
                    MainKeyInput input; input.key = key; input.shift = key == VK_F10;
                    winrt::check_hresult(ResolveMainKey(behavior, input).action == MainKeyAction::OpenCardMenu ? S_OK : E_FAIL);
                    input.repeated = true;
                    winrt::check_hresult(ResolveMainKey(behavior, input).action == MainKeyAction::Ignore ? S_OK : E_FAIL);
                    input.repeated = false; input.area = InputArea::Search;
                    winrt::check_hresult(ResolveMainKey(behavior, input).action == MainKeyAction::None ? S_OK : E_FAIL);
                    input.area = InputArea::Other;
                    winrt::check_hresult(ResolveMainKey(behavior, input).action == MainKeyAction::None ? S_OK : E_FAIL);
                    input.area = InputArea::History; input.composing = true;
                    winrt::check_hresult(ResolveMainKey(behavior, input).action == MainKeyAction::None ? S_OK : E_FAIL);
                    input.composing = false; input.blocked = true;
                    winrt::check_hresult(ResolveMainKey(behavior, input).action == MainKeyAction::None ? S_OK : E_FAIL);
                }
            }
            currentStage = 58;
            {
                ActiveHistoryForTest activeHistory;
                using namespace vpaste::winui;
                using namespace winrt::Windows::Data::Json;
                const auto oldBehavior = g_behavior;
                g_historyView = {};
                const auto resultRows = [&](const wchar_t *prefix, int count, bool more, bool append = false) {
                    JsonArray items;
                    for (int i = 0; i < count; ++i) {
                        JsonObject item; item.Insert(L"hash", JsonValue::CreateStringValue(prefix + std::to_wstring(i)));
                        item.Insert(L"itemType", JsonValue::CreateStringValue(L"Text")); items.Append(item);
                    }
                    JsonObject data; data.Insert(L"items", items); data.Insert(L"hasMore", JsonValue::CreateBooleanValue(more));
                    data.Insert(L"nextId", JsonValue::CreateNumberValue(append ? 48 : 36));
                    data.Insert(L"nextTime", JsonValue::CreateNumberValue(append ? 4800 : 3600));
                    JsonObject response; response.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(g_latestHistoryRequestId)));
                    response.Insert(L"op", JsonValue::CreateStringValue(append ? L"queryMore" : L"query")); response.Insert(L"data", data);
                    ApplyResponse(winrt::to_string(response.Stringify()));
                };
                const auto scrollTo = [&](double offset) {
                    g_panel.historyScroll.ChangeView(winrt::box_value(offset).as<winrt::Windows::Foundation::IReference<double>>(), nullptr, nullptr, true);
                };
                g_panel.search.Text(L""); g_searchTimer.Stop(); SelectBuiltinCategory(0, false);
                // Retire the earlier tag fixtures before the viewport-only requests.
                g_tagIds.clear(); g_tagNames.clear(); RebuildTagFilter();
                ApplyFilters(JsonArray{});
                RequestHistory(); resultRows(L"viewport-", 36, false);
                co_await AwaitHistoryOffset(0); BindHistoryScroll(); SyncHistoryViewport();
                winrt::check_hresult(g_panel.historyScroll && g_panel.historyScroll.ScrollableWidth() > 1000 &&
                    g_panel.historyScroll.ViewportWidth() > 0 && ScrollViewer::GetVerticalScrollBarVisibility(g_panel.history) == ScrollBarVisibility::Disabled ? S_OK : E_FAIL);
                currentStage = 581;
                scrollTo(1000); co_await AwaitHistoryOffset(1000); g_panel.history.SelectedIndex(5);
                currentStage = 582;
                RequestHistory(); resultRows(L"viewport-", 36, false); co_await AwaitHistoryOffset(1000);
                winrt::check_hresult(g_selectedHash == L"viewport-5" ? S_OK : E_FAIL);
                WindowProc(g_panel.window, kFocusHistory, 0, 0);
                co_await AwaitHistoryOffset(1000);
                winrt::check_hresult(!g_panel.historyScroll.BringIntoViewOnFocusChange() ? S_OK : E_FAIL);
                currentStage = 59;
                g_behavior.retainPosition = true;
                SetVisible(false); SetVisible(true); RequestHistory(); resultRows(L"viewport-", 36, false);
                co_await AwaitHistoryOffset(1000);
                winrt::check_hresult(g_selectedHash == L"viewport-5" ? S_OK : E_FAIL);
                g_behavior.retainPosition = false; SetVisible(false); SetVisible(true);
                // Simulate cached native focus reselecting an old item before
                // the new query. The disabled position setting must still win.
                g_panel.history.SelectedIndex(5);
                RequestHistory(); resultRows(L"viewport-", 36, false); co_await AwaitHistoryOffset(0);
                winrt::check_hresult(g_selectedHash == L"viewport-0" ? S_OK : E_FAIL);
                currentStage = 60;
                scrollTo(1200); co_await AwaitHistoryOffset(1200); g_panel.history.SelectedIndex(6);
                currentStage = 601;
                SetQueueViewActive(true); SetQueueViewActive(false); co_await AwaitHistoryOffset(1200);
                winrt::check_hresult(g_selectedHash == L"viewport-6" ? S_OK : E_FAIL);
                SetTagManagerActive(true); SetTagManagerActive(false);
                currentStage = 602;
                resultRows(L"viewport-", 36, false); co_await AwaitHistoryOffset(1200);
                g_panel.search.Text(L"new query"); g_searchTimer.Stop(); RequestHistory(); resultRows(L"new-", 36, false);
                currentStage = 603;
                co_await AwaitHistoryOffset(0);
                QueueHistoryOffset(1500, g_latestHistoryRequestId);
                HandleMainKey({.key=VK_HOME}); co_await NextNativeFrame();
                winrt::check_hresult(g_panel.history.SelectedIndex() == 0 && !g_historyView.restore &&
                    g_panel.historyScroll.BringIntoViewOnFocusChange() ? S_OK : E_FAIL);
                HandleMainKey({.key=VK_NEXT});
                winrt::check_hresult(g_panel.history.SelectedIndex() == HistoryPageStep(g_panel.historyScroll.ViewportWidth(), kCardWidth + 16) ? S_OK : E_FAIL);
                HandleMainKey({.key=VK_END}); co_await NextNativeFrame();
                winrt::check_hresult(g_panel.history.SelectedIndex() == 35 ? S_OK : E_FAIL);
                currentStage = 61;
                g_panel.search.Text(L""); g_searchTimer.Stop(); RequestHistory(); resultRows(L"viewport-", 36, true);
                co_await AwaitHistoryOffset(0); SyncHistoryViewport();
                const auto pageRequests = [&] {
                    return std::count_if(previewRequests.begin(), previewRequests.end(), [](auto const &bytes) {
                        return JsonObject::Parse(winrt::to_hstring(bytes)).GetNamedString(L"op") == L"queryMore";
                    });
                };
                const auto beforePage = pageRequests(); const auto end = g_panel.historyScroll.ScrollableWidth();
                scrollTo(end); co_await AwaitHistoryOffset(end);
                MaybeLoadMoreHistory(); MaybeLoadMoreHistory(); RequestMoreHistory(true);
                currentStage = 611;
                winrt::check_hresult(pageRequests() == beforePage + 1 && g_historyLoading ? S_OK : E_FAIL);
                auto failure = JsonObject::Parse(LR"({"op":"queryMore","error":"Synthetic page failure"})");
                failure.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(g_latestHistoryRequestId)));
                ApplyResponse(winrt::to_string(failure.Stringify())); MaybeLoadMoreHistory();
                currentStage = 612;
                winrt::check_hresult(pageRequests() == beforePage + 1 && g_historyView.pageFailed && g_panel.more.IsEnabled() ? S_OK : E_FAIL);
                RequestMoreHistory();
                currentStage = 613;
                winrt::check_hresult(pageRequests() == beforePage + 2 && !g_historyView.pageFailed ? S_OK : E_FAIL);
                resultRows(L"page-", 12, true, true); SyncHistoryViewport(); co_await AwaitHistoryOffset(end);
                currentStage = 614;
                winrt::check_hresult(g_hashes.size() == 48 && g_panel.historyScroll.ScrollableWidth() > end ? S_OK : E_FAIL);
                const auto nextEnd = g_panel.historyScroll.ScrollableWidth(); scrollTo(nextEnd); co_await AwaitHistoryOffset(nextEnd);
                MaybeLoadMoreHistory(); winrt::check_hresult(pageRequests() == beforePage + 3 ? S_OK : E_FAIL);
                resultRows(L"empty-", 0, true, true); SyncHistoryViewport(); MaybeLoadMoreHistory();
                winrt::check_hresult(pageRequests() == beforePage + 3 ? S_OK : E_FAIL);
                currentStage = 62;
                RequestHistory();
                const auto refresh = requestAt(previewRequests.size() - 1);
                winrt::check_hresult(refresh.GetNamedString(L"op") == L"query" && refresh.GetNamedNumber(L"limit") == 48 ? S_OK : E_FAIL);
                resultRows(L"viewport-", 48, false); SyncHistoryViewport(); co_await AwaitHistoryOffset(nextEnd);
                winrt::check_hresult(g_hashes.size() == 48 ? S_OK : E_FAIL);
                g_behavior = oldBehavior; RequestHistory(); resultRows(L"viewport-", 36, false);
                QueueHistoryOffset(0, g_latestHistoryRequestId); SyncHistoryViewport(); co_await AwaitHistoryOffset(0);
            }
            currentStage = 63;
            {
                using namespace winrt::Microsoft::UI::Xaml;
                using namespace winrt::Microsoft::UI::Xaml::Controls;
                SetTagManagerActive(true);
                Border fixture; fixture.Padding(vpaste::winui::UniformThickness(12));
                g_panel.xamlSource.Content(fixture); ResizeIsland();
                co_await vpaste::winui::TestRecordTagEditorControls(fixture, currentStage);
                SetTagManagerActive(false); co_await NextNativeFrame();
            }
            currentStage = 67;
            {
                using namespace winrt::Microsoft::UI::Xaml;
                using namespace winrt::Microsoft::UI::Xaml::Controls;
                using namespace winrt::Windows::Data::Json;
                const bool useEnglish = vpaste::winui::translations.empty();
                WindowProc(g_panel.window, kSetLanguage, true, 0);
                g_tagIds = {9, 10}; g_tagNames = {L"Work", L"Notes"}; RebuildTagFilter();
                SelectBuiltinCategory(2, false);
                g_panel.search.Text(L"keep"); g_searchTimer.Stop(); RequestHistory();
                auto result = JsonObject::Parse(LR"({"op":"query","data":{"hasMore":false,"items":[
                    {"hash":"single-tag","itemType":"File","previewText":"A.txt","tags":[{"id":9,"name":"Work"}]},
                    {"hash":"multi-tag","itemType":"File","previewText":"B.txt","tags":[{"id":9,"name":"Work"},{"id":10,"name":"Notes"}]}]}})");
                result.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(g_latestHistoryRequestId)));
                ApplyResponse(winrt::to_string(result.Stringify())); co_await AwaitHistoryOffset(0);
                currentStage = 671;
                const auto badge = g_panel.rows[1].tags.Parent().as<Border>();
                winrt::check_hresult(badge.IsLoaded() && !badge.try_as<Button>() &&
                    g_panel.rows[1].recordTags->Pills().Children().Size() == 2 &&
                    !g_panel.rows[1].tagChip.IsHitTestVisible() ? S_OK : E_FAIL);
                const auto beforeMenu = previewRequests.size();
                winrt::check_hresult(!g_panel.rows[0].contextMenu ? S_OK : E_FAIL);
                currentStage = 672;
                for (const auto key : {VK_APPS, VK_F10}) {
                    winrt::check_hresult(HandleMainKey({.key = static_cast<std::uint32_t>(key), .shift = key == VK_F10}) ? S_OK : E_FAIL);
                    co_await NextNativeFrame();
                    const auto cardMenu = g_panel.rows[0].contextMenu;
                    if (!cardMenu || !cardMenu.IsOpen()) std::fprintf(stderr, "WinUI menu-key check: key=%d foreground=%d selected=%d\n", key, GetForegroundWindow() == g_panel.window, g_panel.history.SelectedIndex());
                    winrt::check_hresult(cardMenu && cardMenu.IsOpen() ? S_OK : E_FAIL); co_await CloseNativeFlyout(cardMenu);
                }
                const auto cardMenu = EnsureCardContextMenu(g_panel.rows[0], g_hashes[0]);
                currentStage = 673;
                const auto tagMenu = CardMenuBranch(cardMenu, L"Tags");
                winrt::check_hresult(tagMenu && tagMenu.Items().GetAt(0).as<ToggleMenuFlyoutItem>().IsChecked() &&
                    tagMenu.Items().GetAt(1).as<ToggleMenuFlyoutItem>().Text() == L"Notes" ? S_OK : E_FAIL);
                cardMenu.ShowAt(g_panel.rows[0].surface); co_await NextNativeFrame();
                ExpandCardMenuBranch(FindCardMenuCommand(cardMenu, L"Tags"));
                co_await NextNativeFrame();
                currentStage = 674;
                const auto option = tagMenu.Items().GetAt(1).as<ToggleMenuFlyoutItem>();
                co_await AwaitNativeLoaded(option);
                const auto toggle = Automation::Peers::FrameworkElementAutomationPeer::CreatePeerForElement(option)
                    .GetPattern(Automation::Peers::PatternInterface::Toggle).try_as<Automation::Provider::IToggleProvider>();
                winrt::check_hresult(toggle ? S_OK : E_NOINTERFACE);
                const auto beforeAssign = previewRequests.size();
                toggle.Toggle();
                co_await NextNativeFrame();
                winrt::check_hresult(previewRequests.size() > beforeAssign &&
                    requestAt(previewRequests.size() - 1).GetNamedString(L"op") == L"assignTag" &&
                    requestAt(previewRequests.size() - 1).GetNamedString(L"hash") == L"single-tag" &&
                    requestAt(previewRequests.size() - 1).GetNamedNumber(L"tagId") == 10 ? S_OK : E_FAIL);
                co_await CloseNativeFlyout(cardMenu);
                for (std::size_t i = beforeMenu; i < previewRequests.size(); ++i) {
                    const auto operation = requestAt(i).GetNamedString(L"op");
                    winrt::check_hresult(operation != L"paste" && operation != L"pastePlain" && operation != L"quickPaste" &&
                        operation != L"dragPrepare" ? S_OK : E_FAIL);
                }
                currentStage = 675;
                g_tagIds = {10, 9}; g_tagNames = {L"Notes", L"Renamed"}; RebuildTagFilter(); ShowRecordTagEditor(9);
                co_await NextNativeFrame();
                winrt::check_hresult(g_panel.recordTagEditor->IsOpen() && g_panel.recordTagEditor->TestName() == L"Renamed" ? S_OK : E_FAIL);
                g_panel.recordTagEditor->Hide();
                g_tagIds = {10}; g_tagNames = {L"Notes"}; RebuildTagFilter();
                const auto beforeStale = previewRequests.size(); ShowRecordTagEditor(9);
                winrt::check_hresult(!g_panel.recordTagEditor->IsOpen() && previewRequests.size() == beforeStale ? S_OK : E_FAIL);
                const auto add = g_panel.addTag.Flyout().as<MenuFlyout>();
                currentStage = 676;
                const auto dynamicTab = DynamicTab(L"record:10");
                const auto tabMenu = DynamicTabMenu(dynamicTab);
                const auto dynamicPadding = dynamicTab.Padding();
                winrt::check_hresult(add.Items().Size() == 2 && !dynamicTab.ContextFlyout() &&
                    tabMenu && tabMenu.Items().Size() == 3 &&
                    tabMenu.Items().GetAt(1).try_as<MenuFlyoutSeparator>() &&
                    tabMenu.ShouldConstrainToRootBounds() &&
                    tabMenu.Placement() == Controls::Primitives::FlyoutPlacementMode::BottomEdgeAlignedLeft &&
                    dynamicTab.VerticalContentAlignment() == VerticalAlignment::Center &&
                    dynamicPadding.Top == 0 && dynamicPadding.Bottom == 0 &&
                    add.Items().GetAt(1).as<MenuFlyoutItem>().Text() == L"Record Tag" &&
                    add.Items().GetAt(0).as<MenuFlyoutItem>().Text() == L"Filter Tag" &&
                    tabMenu.Items().GetAt(0).as<MenuFlyoutItem>().Text() == L"Edit tag" ? S_OK : E_FAIL);
                g_searchSubmitRequestId = g_latestQueryId;
                currentStage = 677;
                ShowRecordTagEditor(10); co_await NextNativeFrame();
                const auto beforeEditorKey = previewRequests.size();
                ActivateHistoryIndex(0, false, true);
                winrt::check_hresult(g_panel.recordTagEditor->IsOpen() && NativeEditorOpen() &&
                    g_searchSubmitRequestId == 0 && previewRequests.size() == beforeEditorKey &&
                    !HandleMainKey({.key = VK_HOME}) ? S_OK : E_FAIL);
                currentStage = 68;
                g_panel.recordTagEditor->Hide(); ShowRecordTagEditor(); co_await NextNativeFrame();
                co_await AwaitNativeLoaded(g_panel.recordTagEditor->TestRoot());
                currentStage = 681;
                g_panel.recordTagEditor->TestName(L"New saved tag"); g_panel.recordTagEditor->TestSave();
                const auto saveTag = requestAt(previewRequests.size() - 1);
                if (saveTag.GetNamedString(L"op") != L"recordTagCreate") std::fprintf(stderr,
                    "WinUI tag save readiness: open=%d loaded=%d last=%ls\n", g_panel.recordTagEditor->IsOpen(),
                    g_panel.recordTagEditor->TestRoot().IsLoaded(), saveTag.GetNamedString(L"op").c_str());
                winrt::check_hresult(saveTag.GetNamedString(L"op") == L"recordTagCreate" && saveTag.GetNamedString(L"name") == L"New saved tag" ? S_OK : E_FAIL);
                auto savedTag = JsonObject::Parse(LR"({"op":"recordTagCreate","data":{"tag":{"id":11,"name":"New saved tag"}}})");
                savedTag.Insert(L"id", saveTag.GetNamedValue(L"id")); ApplyResponse(winrt::to_string(savedTag.Stringify()));
                currentStage = 682;
                auto updatedTags = JsonObject::Parse(LR"({"op":"tags","data":{"items":[{"id":10,"name":"Notes"},{"id":11,"name":"New saved tag"}]}})");
                updatedTags.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(g_latestTagsRequestId)));
                ApplyResponse(winrt::to_string(updatedTags.Stringify()));
                winrt::check_hresult(!g_panel.recordTagEditor->IsOpen() && g_selectedTagId == 11 &&
                    !g_panel.filter.SelectedItem() && g_panel.customTabs.SelectedItem().Text() == L"New saved tag" ? S_OK : E_FAIL);
                SetVisible(false); winrt::check_hresult(!g_panel.recordTagEditor->IsOpen() ? S_OK : E_FAIL);
                SetVisible(true); WindowProc(g_panel.window, kSetLanguage, useEnglish, 0);
            }
            currentStage = 69;
            {
                SetTagManagerActive(true);
                winrt::Microsoft::UI::Xaml::Controls::Border fixture;
                fixture.Padding(vpaste::winui::UniformThickness(12));
                g_panel.xamlSource.Content(fixture); ResizeIsland();
                co_await vpaste::winui::TestCardContentControls(fixture, currentStage,
                    winrt::Windows::Data::Json::JsonArray::Parse(winrt::to_hstring(fileFixtures)));
                SetTagManagerActive(false); co_await NextNativeFrame();
            }
            currentStage = 71;
            {
                using namespace winrt::Microsoft::UI::Xaml;
                using namespace winrt::Microsoft::UI::Xaml::Controls;
                using namespace winrt::Windows::Data::Json;
                g_panel.search.Text(L"hello tag:Work"); g_searchTimer.Stop(); RequestHistory();
                auto result = JsonObject::Parse(LR"({"op":"query","data":{"highlightTerms":["tag:Work","hello"],"hasMore":false,"items":[
                    {"hash":"content-text","itemType":"Text","previewText":"😀 HELLO reference tag:Work"},
                    {"hash":"content-file","itemType":"File","previewText":"hello.txt"},
                    {"hash":"content-image","itemType":"Image","previewText":"Tiny image"}]}})");
                result.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(g_latestHistoryRequestId)));
                ApplyResponse(winrt::to_string(result.Stringify())); co_await AwaitHistoryOffset(0);
                const auto cardResult = [&](const wchar_t *hash, std::uint64_t request, JsonObject data) {
                    data.Insert(L"hash", JsonValue::CreateStringValue(hash));
                    JsonObject response; response.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(request)));
                    response.Insert(L"op", JsonValue::CreateStringValue(L"card")); response.Insert(L"data", data);
                    ApplyResponse(winrt::to_string(response.Stringify()));
                };
                const auto cardError = [&](std::uint64_t request) {
                    JsonObject response; response.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(request)));
                    response.Insert(L"op", JsonValue::CreateStringValue(L"card")); response.Insert(L"error", JsonValue::CreateStringValue(L"Synthetic preview failure"));
                    ApplyResponse(winrt::to_string(response.Stringify()));
                };
                currentStage = 710;
                winrt::check_hresult(g_highlightTerms == vpaste::winui::SearchTerms{L"tag:Work", L"hello"} &&
                    FindCard(L"content-text")->preview.TextHighlighters().Size() == 1 &&
                    FindCard(L"content-text")->preview.TextHighlighters().GetAt(0).Ranges().GetAt(0).StartIndex == 3 ? S_OK : E_FAIL);
                cardResult(L"content-file", FindCard(L"content-file")->cardRequestId,
                    JsonObject::Parse(LR"({"displayText":"hello.txt","displayTitle":"hello.txt","displaySubtitle":"C:\\hello\\file.txt"})"));
                currentStage = 711;
                winrt::check_hresult(FindCard(L"content-file")->preview.TextHighlighters().Size() == 1 &&
                    FindCard(L"content-file")->subtitle.TextHighlighters().Size() == 1 ? S_OK : E_FAIL);
                RequestCardDetails(L"content-file", true);
                cardResult(L"content-file", FindCard(L"content-file")->cardRequestId,
                    JsonObject::Parse(LR"({"visualType":"Image","displayTitle":"photo.png"})"));
                winrt::check_hresult(FindCard(L"content-file")->itemType == L"File" &&
                    FindCard(L"content-file")->type.Text() == ItemTypeLabel(L"Image") ? S_OK : E_FAIL);
                RequestCardDetails(L"content-file", true);
                cardResult(L"content-file", FindCard(L"content-file")->cardRequestId, JsonObject{});
                winrt::check_hresult(FindCard(L"content-file")->type.Text() == ItemTypeLabel(L"File") ? S_OK : E_FAIL);
                const auto imageRequest = FindCard(L"content-image")->cardRequestId;
                const auto globalStatus = g_panel.status.Text(); cardError(imageRequest);
                currentStage = 712;
                winrt::check_hresult(FindCard(L"content-image")->detailState == CardDetailState::Failed &&
                    FindCard(L"content-image")->retryDetails.IsEnabled() && g_panel.status.Text() == globalStatus &&
                    FindCard(L"content-image")->preview.Text() == L"Tiny image" ? S_OK : E_FAIL);
                const auto beforeRetry = previewRequests.size();
                co_await NextNativeFrame();
                currentStage = 713;
                winrt::check_hresult(IsCardAction(FindCard(L"content-image")->retryDetails) &&
                    IsCardAction(FindCard(L"content-image")->retryDetails.Content()) &&
                    !IsCardAction(FindCard(L"content-image")->surface) ? S_OK : E_FAIL);
                Automation::Peers::FrameworkElementAutomationPeer::CreatePeerForElement(FindCard(L"content-image")->retryDetails)
                    .GetPattern(Automation::Peers::PatternInterface::Invoke).as<Automation::Provider::IInvokeProvider>().Invoke();
                co_await NextNativeFrame();
                const auto retry = requestAt(previewRequests.size() - 1);
                const auto retryId = FindCard(L"content-image")->cardRequestId;
                RequestCardDetails(L"content-image", true);
                currentStage = 714;
                winrt::check_hresult(previewRequests.size() == beforeRetry + 1 && retry.GetNamedString(L"op") == L"card" &&
                    retry.GetNamedString(L"argument") == L"refresh" && retry.GetNamedString(L"hash") == L"content-image" &&
                    retry.GetNamedNumber(L"cardScale") > 0 && FindCard(L"content-image")->detailState == CardDetailState::Loading ? S_OK : E_FAIL);
                cardError(imageRequest);
                cardResult(L"content-image", imageRequest, JsonObject::Parse(LR"({"displayText":"OLD","mediaError":"Old failure"})"));
                currentStage = 715;
                winrt::check_hresult(FindCard(L"content-image")->detailState == CardDetailState::Loading &&
                    FindCard(L"content-image")->preview.Text() == L"Tiny image" ? S_OK : E_FAIL);
                cardResult(L"content-image", retryId, JsonObject::Parse(LR"({"dimensions":"24 × 16","media":{"width":24,"height":16,"isGif":true,"format":"GIF","sourceBytes":4096,"previewLimited":true}})"));
                currentStage = 716;
                winrt::check_hresult(FindCard(L"content-image")->detailState == CardDetailState::Limited &&
                    FindCard(L"content-image")->retryDetails.Visibility() == Visibility::Collapsed &&
                    FindCard(L"content-image")->image.MaxWidth() == 24 && FindCard(L"content-image")->image.MaxHeight() == 16 &&
                    FindCard(L"content-image")->dimensions.Text() == L"24 × 16" ? S_OK : E_FAIL);

                currentStage = 72;
                // One unique, synthetic PNG, deleted by its scoped owner even
                // when an assertion fails. No user image or history is edited.
                wchar_t tempDirectory[MAX_PATH]{}, imagePath[MAX_PATH]{};
                const auto tempLength = GetTempPathW(MAX_PATH, tempDirectory);
                winrt::check_bool(tempLength > 0 && tempLength < MAX_PATH);
                winrt::check_bool(GetTempFileNameW(tempDirectory, L"vpc", 0, imagePath));
                struct RemoveFixture {
                    std::wstring path;
                    ~RemoveFixture() { (void)DeleteFileW(path.c_str()); }
                } removeFixture{imagePath};
                const auto file = co_await winrt::Windows::Storage::StorageFile::GetFileFromPathAsync(imagePath);
                {
                    const auto stream = co_await file.OpenAsync(winrt::Windows::Storage::FileAccessMode::ReadWrite);
                    const auto encoder = co_await winrt::Windows::Graphics::Imaging::BitmapEncoder::CreateAsync(
                        winrt::Windows::Graphics::Imaging::BitmapEncoder::PngEncoderId(), stream);
                    std::vector<std::uint8_t> pixels(8 * 6 * 4, 255);
                    encoder.SetPixelData(winrt::Windows::Graphics::Imaging::BitmapPixelFormat::Bgra8,
                        winrt::Windows::Graphics::Imaging::BitmapAlphaMode::Premultiplied, 8, 6, 96, 96, pixels);
                    co_await encoder.FlushAsync();
                }
                RequestCardDetails(L"content-image", true);
                const auto bitmapRequest = FindCard(L"content-image")->cardRequestId;
                auto imageData = JsonObject::Parse(LR"({"dimensions":"8 × 6","cardPixelWidth":240,"media":{"width":8,"height":6,"format":"PNG","sourceBytes":128}})");
                imageData.Insert(L"assetPath", JsonValue::CreateStringValue(imagePath));
                imageData.Insert(L"appIconPath", JsonValue::CreateStringValue(imagePath));
                cardResult(L"content-image", bitmapRequest, imageData);
                co_await AwaitCardDetailState(L"content-image", bitmapRequest, CardDetailState::Ready);
                const auto decoded = FindCard(L"content-image")->image.Source().as<Media::Imaging::BitmapImage>();
                winrt::check_hresult(decoded.PixelWidth() > 0 && FindCard(L"content-image")->image.MaxWidth() == 8 &&
                    FindCard(L"content-image")->image.MaxHeight() == 6 && FindCard(L"content-image")->contentIcon.Visibility() == Visibility::Collapsed ? S_OK : E_FAIL);
                auto &photo = *FindCard(L"content-image");
                winrt::check_hresult(photo.sourceIcon.Source() && photo.sourceFrame.Visibility() == Visibility::Visible &&
                    photo.fileInvalidBadge.Width() == 24 && photo.fileInvalidBadge.Height() == 24 &&
                    photo.fileInvalidBadge.Child().as<FontIcon>().FontSize() == vpaste::winui::CompactIconSize ? S_OK : E_FAIL);
                const auto neutralSourceHeader = photo.header.Background().as<Media::LinearGradientBrush>();
                winrt::check_hresult(neutralSourceHeader.GradientStops().Size() == 2 &&
                    neutralSourceHeader.GradientStops().GetAt(0).Color() == Rgb(116, 124, 135) &&
                    neutralSourceHeader.GradientStops().GetAt(1).Color() == Rgb(86, 94, 104) ? S_OK : E_FAIL);
                winrt::check_hresult(!photo.mediaFrame.Background() && photo.imageMatte.Width() == 8 &&
                    photo.imageMatte.Height() == 6 && photo.imageMatte.Background() &&
                    photo.dimensions.TransformToVisual(photo.mediaFrame).TransformPoint({0, 0}).Y < photo.mediaFrame.ActualHeight()
                    ? S_OK : E_FAIL);
                currentStage = 73;
                RequestCardDetails(L"content-image", true);
                const auto newer = FindCard(L"content-image")->cardRequestId;
                CompleteCardBitmap(L"content-image", bitmapRequest, decoded, false, L"Old decoder failure");
                winrt::check_hresult(FindCard(L"content-image")->detailState == CardDetailState::Loading ? S_OK : E_FAIL);
                imageData.Remove(L"appIconPath");
                cardResult(L"content-image", newer, imageData); co_await AwaitCardDetailState(L"content-image", newer, CardDetailState::Ready);
                winrt::check_hresult(!FindCard(L"content-image")->sourceIcon.Source() &&
                    FindCard(L"content-image")->sourceFrame.Visibility() == Visibility::Collapsed ? S_OK : E_FAIL);
                CompleteCardBitmap(L"content-image", bitmapRequest, decoded, false, L"Late old failure");
                winrt::check_hresult(FindCard(L"content-image")->detailState == CardDetailState::Ready &&
                    FindCard(L"content-image")->retryDetails.Visibility() == Visibility::Collapsed ? S_OK : E_FAIL);
                currentStage = 731;
                // GetTempFileName creates an empty file: a real local URI whose
                // bytes cannot decode, without damaging an image or cache entry.
                wchar_t invalidPath[MAX_PATH]{};
                winrt::check_bool(GetTempFileNameW(tempDirectory, L"vpc", 0, invalidPath));
                RemoveFixture removeInvalid{invalidPath};
                RequestCardDetails(L"content-image", true);
                const auto invalidRequest = FindCard(L"content-image")->cardRequestId;
                JsonObject invalidImage;
                invalidImage.Insert(L"assetPath", JsonValue::CreateStringValue(invalidPath));
                cardResult(L"content-image", invalidRequest, invalidImage);
                co_await AwaitCardDetailState(L"content-image", invalidRequest, CardDetailState::Failed);
                winrt::check_hresult(FindCard(L"content-image")->retryDetails.Visibility() == Visibility::Visible &&
                    FindCard(L"content-image")->contentIcon.Visibility() == Visibility::Visible &&
                    FindCard(L"content-image")->image.Visibility() == Visibility::Collapsed ? S_OK : E_FAIL);
                RequestCardDetails(L"content-image", true);
                const auto recovered = FindCard(L"content-image")->cardRequestId;
                cardResult(L"content-image", recovered, imageData);
                co_await AwaitCardDetailState(L"content-image", recovered, CardDetailState::Ready);
                currentStage = 74;
                RequestCardDetails(L"content-image", true);
                cardResult(L"content-image", FindCard(L"content-image")->cardRequestId,
                    JsonObject::Parse(LR"({"media":{"width":8,"height":6,"previewLimited":true}})"));
                winrt::check_hresult(FindCard(L"content-image")->detailState == CardDetailState::Limited &&
                    !FindCard(L"content-image")->image.Source() && FindCard(L"content-image")->image.Visibility() == Visibility::Collapsed &&
                    FindCard(L"content-image")->imageMatte.Visibility() == Visibility::Collapsed &&
                    FindCard(L"content-image")->contentIcon.Visibility() == Visibility::Visible &&
                    FindCard(L"content-image")->detailFeedback.Visibility() == Visibility::Visible &&
                    !FindCard(L"content-image")->detailStatus.Text().empty() &&
                    FindCard(L"content-image")->retryDetails.Visibility() == Visibility::Collapsed ? S_OK : E_FAIL);

                // 741: 验证 animationLimited + 有效静态海报时底部展示轻量静态预览提示，且无误导重试按钮。
                currentStage = 741;
                RequestCardDetails(L"content-image", true);
                const auto stillPreviewReq = FindCard(L"content-image")->cardRequestId;
                auto stillGifData = JsonObject::Parse(
                    LR"({"dimensions":"8 × 6","cardPixelWidth":240,"isGif":true,"media":{"width":8,"height":6,"isGif":true,"format":"GIF","sourceBytes":12582912,"previewLimited":false,"animationLimited":true}})");
                stillGifData.Insert(L"assetPath", JsonValue::CreateStringValue(imagePath));
                cardResult(L"content-image", stillPreviewReq, stillGifData);
                // 收到有图响应时绝不能提前置 Ready，必须保持 Loading 且 imageMatte 为 Collapsed 不遮盖图标。
                winrt::check_hresult(FindCard(L"content-image")->detailState == CardDetailState::Loading &&
                    FindCard(L"content-image")->imageMatte.Visibility() == Visibility::Collapsed ? S_OK : E_FAIL);
                co_await AwaitCardDetailState(L"content-image", stillPreviewReq, CardDetailState::Ready);
                winrt::check_hresult(FindCard(L"content-image")->imageMatte.Visibility() == Visibility::Visible &&
                    FindCard(L"content-image")->detailFeedback.Visibility() == Visibility::Visible &&
                    !FindCard(L"content-image")->detailStatus.Text().empty() &&
                    FindCard(L"content-image")->retryDetails.Visibility() == Visibility::Collapsed ? S_OK : E_FAIL);

                // 742: 隔离红/蓝双帧不透明 GIF 加载完成 ImageOpened 且正确显示 imageMatte。
                currentStage = 742;
                wchar_t gifPath[MAX_PATH]{};
                winrt::check_bool(GetTempFileNameW(tempDirectory, L"vpg", 0, gifPath));
                RemoveFixture removeGif{gifPath};
                {
                    // 标准 1x1 双帧不透明红(#FF0000)/蓝(#0000FF) GIF89a 字节流。
                    static constexpr std::uint8_t kRedBlueTwoFrameGif[] = {
                        0x47,0x49,0x46,0x38,0x39,0x61, 0x01,0x00,0x01,0x00, 0x80,0x00,0x00,
                        0xFF,0x00,0x00, 0x00,0x00,0xFF,
                        0x21,0xFF,0x0B, 0x4E,0x45,0x54,0x53,0x43,0x41,0x50,0x45,0x32,0x2E,0x30, 0x03,0x01,0x00,0x00,0x00,
                        0x21,0xF9,0x04,0x04,0x0A,0x00,0x00,0x00,
                        0x2C,0x00,0x00,0x00,0x00,0x01,0x00,0x01,0x00,0x00, 0x02,0x02,0x44,0x01,0x00,
                        0x21,0xF9,0x04,0x04,0x0A,0x00,0x00,0x00,
                        0x2C,0x00,0x00,0x00,0x00,0x01,0x00,0x01,0x00,0x00, 0x02,0x02,0x4C,0x01,0x00,
                        0x3B
                    };
                    const auto handle = CreateFileW(gifPath, GENERIC_WRITE, 0, nullptr, CREATE_ALWAYS, FILE_ATTRIBUTE_NORMAL, nullptr);
                    winrt::check_bool(handle != INVALID_HANDLE_VALUE);
                    DWORD written = 0;
                    const BOOL ok = WriteFile(handle, kRedBlueTwoFrameGif, static_cast<DWORD>(sizeof(kRedBlueTwoFrameGif)), &written, nullptr);
                    CloseHandle(handle);
                    winrt::check_bool(ok && written == sizeof(kRedBlueTwoFrameGif));
                }
                RequestCardDetails(L"content-image", true);
                const auto gifReq = FindCard(L"content-image")->cardRequestId;
                auto gifCardData = JsonObject::Parse(
                    LR"({"dimensions":"1 × 1","cardPixelWidth":240,"isGif":true,"media":{"width":1,"height":1,"isGif":true,"format":"GIF","sourceBytes":85}})");
                gifCardData.Insert(L"assetPath", JsonValue::CreateStringValue(gifPath));
                cardResult(L"content-image", gifReq, gifCardData);
                winrt::check_hresult(FindCard(L"content-image")->detailState == CardDetailState::Loading &&
                    FindCard(L"content-image")->imageMatte.Visibility() == Visibility::Collapsed ? S_OK : E_FAIL);
                co_await AwaitCardDetailState(L"content-image", gifReq, CardDetailState::Ready);
                {
                    auto &gifCard = *FindCard(L"content-image");
                    const auto decodedGif = gifCard.image.Source().try_as<Media::Imaging::BitmapImage>();
                    winrt::check_hresult(decodedGif && decodedGif.PixelWidth() > 0 &&
                        gifCard.image.Visibility() == Visibility::Visible && gifCard.image.Opacity() == 1.0 &&
                        gifCard.imageMatte.Visibility() == Visibility::Visible &&
                        gifCard.contentIcon.Visibility() == Visibility::Collapsed ? S_OK : E_FAIL);
                }

                // 743: 验证挂图超时计时器触发后自动撤销订阅、隐藏 imageMatte、恢复图标并置 Failed 可重试。
                currentStage = 743;
                {
                    struct ScopedBitmapTimeout {
                        std::int64_t previous = g_cardBitmapLoadTimeoutMs;
                        explicit ScopedBitmapTimeout(std::int64_t ms) noexcept { g_cardBitmapLoadTimeoutMs = ms; }
                        ~ScopedBitmapTimeout() noexcept { g_cardBitmapLoadTimeoutMs = previous; }
                    } shortTimeout{80};
                    RequestCardDetails(L"content-image", true);
                    const auto timeoutReq = FindCard(L"content-image")->cardRequestId;
                    AttachCardBitmap(*FindCard(L"content-image"), L"content-image", timeoutReq, imagePath, 240);
                    // 清空 UriSource 模拟虚拟化/解码层丢回调，验证真实 DispatcherQueueTimer 超时兜底。
                    if (FindCard(L"content-image")->pendingBitmap) FindCard(L"content-image")->pendingBitmap.UriSource(nullptr);
                    winrt::check_hresult(FindCard(L"content-image")->detailState == CardDetailState::Loading &&
                        FindCard(L"content-image")->bitmapLoadTimer != nullptr &&
                        FindCard(L"content-image")->imageMatte.Visibility() == Visibility::Collapsed ? S_OK : E_FAIL);
                    co_await AwaitCardDetailState(L"content-image", timeoutReq, CardDetailState::Failed);
                    auto &timedOut = *FindCard(L"content-image");
                    winrt::check_hresult(!timedOut.bitmapLoadTimer && !timedOut.pendingBitmap &&
                        !timedOut.image.Source() && timedOut.image.Visibility() == Visibility::Collapsed &&
                        timedOut.imageMatte.Visibility() == Visibility::Collapsed &&
                        timedOut.contentIcon.Visibility() == Visibility::Visible &&
                        timedOut.retryDetails.Visibility() == Visibility::Visible &&
                        timedOut.retryDetails.IsEnabled() ? S_OK : E_FAIL);
                }

                // 744: 验证 preserveRenderedHistory 与 LIS 复用遇到未就绪/空图非零 cardRequestId 时自动重置并补查。
                currentStage = 744;
                {
                    auto &stuck = *FindCard(L"content-image");
                    const auto stuckIndex = static_cast<std::size_t>(&stuck - g_panel.rows.data());
                    RequestCardDetails(L"content-image", true);
                    const auto stuckLoadingReq = stuck.cardRequestId;
                    g_panel.cardRequested[stuckIndex] = true;
                    const auto requestsBeforePreserve = previewRequests.size();
                    RequestHistory();
                    result.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(g_latestHistoryRequestId)));
                    ApplyResponse(winrt::to_string(result.Stringify()));
                    winrt::check_hresult(FindCard(L"content-image")->cardRequestId != stuckLoadingReq &&
                        previewRequests.size() > requestsBeforePreserve ? S_OK : E_FAIL);

                    // 模拟 Ready 但 image.Source()==nullptr 的异常空图态，走 LIS 复用分支（追加 1 项纯新增）验证自动解除死锁。
                    auto &ghost = *FindCard(L"content-image");
                    const auto ghostFrame = ghost.frame;
                    const auto ghostReq = ghost.cardRequestId;
                    ghost.image.Source(nullptr);
                    ghost.image.Visibility(Visibility::Collapsed);
                    ghost.detailState = CardDetailState::Ready;
                    g_panel.cardRequested[stuckIndex] = true;
                    auto expanded = JsonObject::Parse(result.Stringify());
                    expanded.GetNamedObject(L"data").GetNamedArray(L"items").Append(
                        JsonObject::Parse(LR"({"hash":"content-extra","itemType":"Text","previewText":"Extra row"})"));
                    const auto requestsBeforeLis = previewRequests.size();
                    RequestHistory();
                    expanded.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(g_latestHistoryRequestId)));
                    ApplyResponse(winrt::to_string(expanded.Stringify()));
                    winrt::check_hresult(FindCard(L"content-image")->frame == ghostFrame &&
                        FindCard(L"content-image")->cardRequestId != ghostReq &&
                        previewRequests.size() > requestsBeforeLis ? S_OK : E_FAIL);

                    // 恢复为原 3 项列表并将 content-image 置为干净的 Limited 态以衔接后续 stage 75/751。
                    RequestHistory();
                    result.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(g_latestHistoryRequestId)));
                    ApplyResponse(winrt::to_string(result.Stringify()));
                    RequestCardDetails(L"content-image", true);
                    cardResult(L"content-image", FindCard(L"content-image")->cardRequestId,
                        JsonObject::Parse(LR"({"media":{"width":8,"height":6,"previewLimited":true}})"));
                    winrt::check_hresult(FindCard(L"content-image")->detailState == CardDetailState::Limited &&
                        FindCard(L"content-image")->imageMatte.Visibility() == Visibility::Collapsed ? S_OK : E_FAIL);
                }
                currentStage = 75;
                cardResult(L"content-text", FindCard(L"content-text")->cardRequestId,
                    JsonObject::Parse(LR"({"displayText":"hello rich fallback","isRichText":true,"rich":{"blocks":[{"runs":[{"text":"hello rich","bold":true}],"rows":[]}]}})"));
                winrt::check_hresult(FindCard(L"content-text")->richFrame.Visibility() == Visibility::Visible &&
                    FindCard(L"content-text")->preview.Visibility() == Visibility::Collapsed ? S_OK : E_FAIL);
                currentStage = 751;
                const auto priorRichFrame = FindCard(L"content-text")->frame;
                const auto priorFileFrame = FindCard(L"content-file")->frame;
                const auto priorImageFrame = FindCard(L"content-image")->frame;
                g_panel.search.Text(L"rich"); g_searchTimer.Stop(); RequestHistory();
                result.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(g_latestHistoryRequestId)));
                result.GetNamedObject(L"data").Insert(L"highlightTerms", JsonArray::Parse(LR"(["rich"])") );
                ApplyResponse(winrt::to_string(result.Stringify()));
                winrt::check_hresult(FindCard(L"content-text")->frame != priorRichFrame &&
                    FindCard(L"content-file")->frame == priorFileFrame &&
                    FindCard(L"content-image")->frame == priorImageFrame ? S_OK : E_FAIL);
                RequestCardDetails(L"content-text");
                cardResult(L"content-text", FindCard(L"content-text")->cardRequestId,
                    JsonObject::Parse(LR"({"displayText":"hello rich fallback","isRichText":true,"rich":{"blocks":[{"runs":[{"text":"hello rich","bold":true}],"rows":[]}]}})"));
                currentStage = 752;
                const auto highlightedRich = FindCard(L"content-text")->richFrame.Child().as<ScrollView>()
                    .Content().as<StackPanel>().Children().GetAt(0).as<RichTextBlock>();
                winrt::check_hresult(highlightedRich.TextHighlighters().Size() == 1 &&
                    highlightedRich.TextHighlighters().GetAt(0).Ranges().GetAt(0).StartIndex == 6 &&
                    highlightedRich.TextHighlighters().GetAt(0).Ranges().GetAt(0).Length == 4 ? S_OK : E_FAIL);
                const auto sameTermsRichFrame = FindCard(L"content-text")->frame;
                RequestHistory();
                result.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(g_latestHistoryRequestId)));
                ApplyResponse(winrt::to_string(result.Stringify()));
                winrt::check_hresult(FindCard(L"content-text")->frame == sameTermsRichFrame ? S_OK : E_FAIL);
                RequestCardDetails(L"content-text", true);
                cardResult(L"content-text", FindCard(L"content-text")->cardRequestId,
                    JsonObject::Parse(LR"({"displayText":"hello refreshed text"})"));
                winrt::check_hresult(FindCard(L"content-text")->richFrame.Visibility() == Visibility::Collapsed &&
                    !FindCard(L"content-text")->richFrame.Child() && FindCard(L"content-text")->richBadgeFrame.Visibility() == Visibility::Collapsed &&
                    FindCard(L"content-text")->preview.Visibility() == Visibility::Visible &&
                    FindCard(L"content-text")->preview.Text() == L"hello refreshed text" ? S_OK : E_FAIL);
                currentStage = 76;
                const auto previousQuery = g_latestHistoryRequestId;
                g_panel.search.Text(L""); g_searchTimer.Stop(); RequestHistory();
                result.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(g_latestHistoryRequestId)));
                const auto data = result.GetNamedObject(L"data"); data.Insert(L"highlightTerms", JsonArray{});
                ApplyResponse(winrt::to_string(result.Stringify()));
                winrt::check_hresult(g_highlightTerms.empty() && FindCard(L"content-text")->preview.TextHighlighters().Size() == 0 ? S_OK : E_FAIL);
                result.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(previousQuery)));
                data.Insert(L"highlightTerms", JsonArray::Parse(LR"(["stale"])") ); ApplyResponse(winrt::to_string(result.Stringify()));
                winrt::check_hresult(g_highlightTerms.empty() ? S_OK : E_FAIL);
            }
            currentStage = 77;
            {
                using namespace winrt::Windows::Data::Json;
                ApplyFilters(JsonArray::Parse(LR"([{"id":"clear-me","name":"Filtered","filter":{"itemType":"Image"}}])"));
                g_panel.customTabs.SelectedItem(g_panel.customTabs.Items().GetAt(0));
                g_panel.search.Text(L"no matches"); g_searchTimer.Stop(); RequestHistory();
                auto empty = JsonObject::Parse(LR"({"op":"query","data":{"items":[],"hasMore":false}})");
                empty.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(g_latestHistoryRequestId)));
                ApplyResponse(winrt::to_string(empty.Stringify())); co_await NextNativeFrame();
                const auto before = previewRequests.size();
                invoke(g_panel.resetFilters); co_await NextNativeFrame();
                const auto last = requestAt(previewRequests.size() - 1);
                winrt::check_hresult(g_selectedFilterId.empty() && !g_panel.customTabs.SelectedItem() &&
                    g_panel.search.Text().empty() && g_selectedTagName.empty() && FilterIndex() == 0 &&
                    last.GetNamedString(L"op") == L"query" && last.GetNamedString(L"filter") == L"all" &&
                    previewRequests.size() == before + 1 ? S_OK : E_FAIL);
                ApplyFilters(JsonArray{});
                currentStage = 78;
                auto items = JsonObject::Parse(LR"({"op":"query","data":{"items":[{"hash":"add-a"},{"hash":"add-b"}],"hasMore":false}})");
                items.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(g_latestHistoryRequestId)));
                ApplyResponse(winrt::to_string(items.Stringify()));
                ToggleQueueSelectionMode(); g_panel.history.UpdateLayout();
                const auto origin = g_panel.rows[1].surface;
                const auto beforeEnter = previewRequests.size();
                winrt::check_hresult(MainInputArea(origin) == vpaste::winui::InputArea::History &&
                    HandleMainKey({.key=VK_RETURN}, origin) &&
                    g_queueSelectedHashes == std::vector<std::wstring>{L"add-b"} ? S_OK : E_FAIL);
                HandleMainKey({.key=VK_RETURN, .repeated=true}, origin);
                winrt::check_hresult(g_queueSelectedHashes == std::vector<std::wstring>{L"add-b"} ? S_OK : E_FAIL);
                HandleMainKey({.key=VK_RETURN, .shift=true}, origin);
                HandleMainKey({.key=VK_RETURN}, g_panel.history);
                winrt::check_hresult(g_queueSelectedHashes.empty() && previewRequests.size() == beforeEnter ? S_OK : E_FAIL);
                g_panel.history.SelectedItems().Append(g_panel.history.Items().GetAt(0));
                AddSelectedItemsToQueue(); const auto add = requestAt(previewRequests.size() - 1);
                const auto afterAdd = previewRequests.size();
                AddSelectedItemsToQueue();
                winrt::check_hresult(previewRequests.size() == afterAdd ? S_OK : E_FAIL);
                RequestHistory();
                items.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(g_latestHistoryRequestId)));
                ApplyResponse(winrt::to_string(items.Stringify()));
                winrt::check_hresult(!g_panel.queueAdd.IsEnabled() ? S_OK : E_FAIL);
                auto failure = JsonObject::Parse(LR"({"op":"queueAdd","error":"Synthetic queue capacity failure"})");
                failure.Insert(L"id", add.GetNamedValue(L"id")); ApplyResponse(winrt::to_string(failure.Stringify()));
                winrt::check_hresult(g_panel.queueAdd.IsEnabled() && g_queueSelectedHashes == std::vector<std::wstring>{L"add-a"} ? S_OK : E_FAIL);
                AddSelectedItemsToQueue(); const auto retriedAdd = requestAt(previewRequests.size() - 1);
                g_panel.history.SelectedItems().Append(g_panel.history.Items().GetAt(1));
                ApplyResponse(winrt::to_string(failure.Stringify()));
                winrt::check_hresult(!g_panel.queueAdd.IsEnabled() && g_queueSelectedHashes.size() == 2 ? S_OK : E_FAIL);
                JsonObject added;
                added.Insert(L"op", JsonValue::CreateStringValue(L"queueAdd")); added.Insert(L"id", retriedAdd.GetNamedValue(L"id"));
                added.Insert(L"data", JsonObject::Parse(LR"({"revision":90,"busy":false,"items":[]})"));
                ApplyResponse(winrt::to_string(added.Stringify()));
                winrt::check_hresult(g_queueSelectionMode && g_panel.queueAdd.IsEnabled() &&
                    g_queueSelectedHashes == std::vector<std::wstring>{L"add-b"} && g_panel.history.SelectedItems().Size() == 1 ? S_OK : E_FAIL);
                ApplyResponse(winrt::to_string(added.Stringify()));
                winrt::check_hresult(g_queueSelectedHashes == std::vector<std::wstring>{L"add-b"} ? S_OK : E_FAIL);
                ToggleQueueSelectionMode();
            }
            currentStage = 79;
            {
                SetTagManagerActive(true);
                Border fixture; fixture.Padding(vpaste::winui::UniformThickness(12));
                g_panel.xamlSource.Content(fixture); ResizeIsland();
                co_await vpaste::winui::TestQueueConsolidationControls(fixture, currentStage);
                co_await vpaste::winui::TestQueueFailureRecoveryControls(fixture, currentStage);
                co_await vpaste::winui::TestQueueRowContinuityControls(fixture, currentStage);
                co_await vpaste::winui::TestQueuePointerReorderControls(fixture, currentStage);
                SetTagManagerActive(false); co_await NextNativeFrame();
            }
            currentStage = 82;
            {
                using namespace winrt::Windows::Data::Json;
                auto response = JsonObject::Parse(LR"({"op":"query","data":{"items":[{"hash":"preview-a"},{"hash":"preview-b"}],"hasMore":false}})");
                response.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(g_latestHistoryRequestId)));
                ApplyResponse(winrt::to_string(response.Stringify()));
                g_panel.history.SelectedIndex(0); RequestSelectedPreview(L"previewToggle");
                auto navigation = JsonObject::Parse(LR"({"op":"previewNavigation","data":{"direction":1,"key":"ArrowRight"}})");
                navigation.GetNamedObject(L"data").Insert(L"sourceRequest", JsonValue::CreateNumberValue(static_cast<double>(g_latestPreviewRequestId)));
                RequestSelectedPreview(L"previewToggle");
                const auto before = previewRequests.size();
                ApplyResponse(winrt::to_string(navigation.Stringify()));
                winrt::check_hresult(g_selectedHash == L"preview-a" && previewRequests.size() == before ? S_OK : E_FAIL);
                navigation.GetNamedObject(L"data").Insert(L"sourceRequest", JsonValue::CreateNumberValue(static_cast<double>(g_latestPreviewRequestId)));
                ApplyResponse(winrt::to_string(navigation.Stringify()));
                winrt::check_hresult(g_selectedHash == L"preview-b" && requestAt(previewRequests.size() - 1).GetNamedString(L"hash") == L"preview-b" ? S_OK : E_FAIL);
                navigation.GetNamedObject(L"data").Insert(L"sourceRequest", JsonValue::CreateNumberValue(static_cast<double>(g_latestPreviewRequestId)));
                navigation.GetNamedObject(L"data").Insert(L"direction", JsonValue::CreateNumberValue(-1));
                (void)SendRequest(L"previewDismiss"); const auto dismissed = previewRequests.size();
                ApplyResponse(winrt::to_string(navigation.Stringify()));
                winrt::check_hresult(g_selectedHash == L"preview-b" && previewRequests.size() == dismissed ? S_OK : E_FAIL);
            }
            {
                winrt::Microsoft::UI::Xaml::Controls::Border fixture;
                g_panel.xamlSource.Content(fixture); ResizeIsland();
                co_await vpaste::winui::TestFilterEditorControls(fixture, currentStage);
                g_panel.xamlSource.Content(g_panel.dockHost); ResizeIsland();
                co_await NextNativeFrame();
            }
            currentStage = 88;
            {
                using namespace winrt::Microsoft::UI::Xaml;
                using namespace winrt::Microsoft::UI::Xaml::Controls;
                using namespace winrt::Windows::Data::Json;
                ApplyFilters(JsonArray::Parse(LR"([{"id":"saved","name":"Old draft","filter":{}}])"));
                const auto capturedDraft = g_customFilters.front();
                ApplyFilters(JsonArray::Parse(LR"([{"id":"saved","name":"Current filter name","filter":{"favorite":"yes"}}])"));
                ShowFilterEditor(capturedDraft); co_await NextNativeFrame();
                winrt::check_hresult(g_panel.filterEditor->TestName() == L"Current filter name" ? S_OK : E_FAIL);
                g_panel.filterEditor->Hide(); co_await NextNativeFrame();
                std::uint32_t index = 0;
                winrt::check_hresult(g_panel.filterStrip.Children().IndexOf(g_panel.addTag, index) &&
                    index == g_panel.filterStrip.Children().Size() - 1 ? S_OK : E_FAIL);
                winrt::check_hresult(g_panel.customTabs.Items().GetAt(0).MaxWidth() <= 200 &&
                    !ToolTipService::GetToolTip(g_panel.customTabs.Items().GetAt(0)) &&
                    Automation::AutomationProperties::GetName(g_panel.customTabs.Items().GetAt(0)) == L"Current filter name" ? S_OK : E_FAIL);
                g_panel.customTabs.SelectedItem(g_panel.customTabs.Items().GetAt(0));
                ApplyFilters(JsonArray{}); ShowFilterEditor(capturedDraft);
                winrt::check_hresult(!g_panel.filterEditor->IsOpen() && g_selectedFilterId.empty() && FilterIndex() == 0 ? S_OK : E_FAIL);

                currentStage = 89;
                const auto render = [&](JsonArray const &items) {
                    RequestHistory();
                    JsonObject data; data.Insert(L"items", items); data.Insert(L"hasMore", JsonValue::CreateBooleanValue(false));
                    JsonObject response; response.Insert(L"op", JsonValue::CreateStringValue(L"query")); response.Insert(L"data", data);
                    response.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(g_latestHistoryRequestId)));
                    ApplyResponse(winrt::to_string(response.Stringify()));
                };
                render(JsonArray::Parse(LR"([{"id":10,"hash":"first"},{"id":20,"hash":"before-edit"}])"));
                g_panel.history.SelectedIndex(1);
                render(JsonArray::Parse(LR"([{"id":10,"hash":"first"},{"id":20,"hash":"after-edit"}])"));
                winrt::check_hresult(g_selectedHash == L"after-edit" && g_panel.history.SelectedIndex() == 1 ? S_OK : E_FAIL);
                render(JsonArray::Parse(LR"([{"id":20,"hash":"after-edit"},{"id":10,"hash":"first"}])"));
                winrt::check_hresult(g_selectedHash == L"after-edit" && g_panel.history.SelectedIndex() == 0 ? S_OK : E_FAIL);

                currentStage = 90;
                ApplyFilters(JsonArray::Parse(LR"([{"id":"saved","name":"Work","filter":{}}])"));
                g_panel.customTabs.SelectedItem(g_panel.customTabs.Items().GetAt(0));
                g_panel.search.Text(L"memo"); g_searchTimer.Stop();
                const auto beforeClose = g_latestHistoryRequestId;
                SetVisible(false);
                ApplyResponse(R"({"op":"editorClosed","data":{}})"); co_await NextNativeFrame();
                winrt::check_hresult(IsWindowVisible(g_panel.window) && g_selectedFilterId == L"saved" &&
                    g_panel.search.Text() == L"memo" && g_selectedHash == L"after-edit" &&
                    g_latestHistoryRequestId == beforeClose ? S_OK : E_FAIL);
                g_panel.search.Text(L""); g_searchTimer.Stop(); SelectBuiltinCategory(0, false); ApplyFilters(JsonArray{});

                currentStage = 91;
                JsonArray manyTabs;
                for (int index = 0; index < 12; ++index) {
                    JsonObject tab;
                    tab.Insert(L"id", JsonValue::CreateStringValue(L"overflow-" + winrt::to_hstring(index)));
                    tab.Insert(L"name", JsonValue::CreateStringValue(L"Long filter name " + winrt::to_hstring(index)));
                    tab.Insert(L"filter", JsonObject{}); manyTabs.Append(tab);
                }
                ApplyFilters(manyTabs);
                g_panel.customTabs.SelectedItem(g_panel.customTabs.Items().GetAt(11));
                const auto visible = [&] {
                    const auto selected = g_panel.customTabs.SelectedItem();
                    if (!selected || !selected.IsLoaded()) return false;
                    const auto bounds = selected.TransformToVisual(g_panel.filterScroll).TransformBounds(
                        {0, 0, static_cast<float>(selected.ActualWidth()), static_cast<float>(selected.ActualHeight())});
                    return bounds.Width > 0 && bounds.X >= -1 && bounds.X + bounds.Width <= g_panel.filterScroll.ActualWidth() + 1;
                };
                for (int frame = 0; frame < 30 && !visible(); ++frame) co_await NextNativeFrame();
                if (!visible()) {
                    const auto selected = g_panel.customTabs.SelectedItem();
                    const auto bounds = selected.TransformToVisual(g_panel.filterScroll).TransformBounds(
                        {0, 0, static_cast<float>(selected.ActualWidth()), static_cast<float>(selected.ActualHeight())});
                    std::fprintf(stderr, "WinUI category overflow: root=%.1f viewport=%.1f item=%.1f,%.1f scroll=%.1f/%.1f add=%.1f\n",
                        g_panel.root.ActualWidth(), g_panel.filterScroll.ActualWidth(), bounds.X, bounds.Width,
                        g_panel.filterScroll.HorizontalOffset(), g_panel.filterScroll.ScrollableWidth(), g_panel.addTag.ActualWidth());
                }
                winrt::check_hresult(visible() && g_panel.addTag.ActualWidth() >= 24 ? S_OK : E_FAIL);
                currentStage = 912;
                g_panel.filterScroll.ChangeView(winrt::box_value(0.0).as<winrt::Windows::Foundation::IReference<double>>(), nullptr, nullptr, true);
                co_await NextNativeFrame(); co_await NextNativeFrame();
                winrt::check_hresult(std::abs(g_panel.filterScroll.HorizontalOffset()) < 0.5 ? S_OK : E_FAIL);
                currentStage = 911;
                ApplyFilters(manyTabs);
                for (int frame = 0; frame < 30 && !visible(); ++frame) co_await NextNativeFrame();
                winrt::check_hresult(visible() && g_selectedFilterId == L"overflow-11" ? S_OK : E_FAIL);

                currentStage = 92;
                ShowFilterEditor(g_customFilters.front()); co_await NextNativeFrame();
                g_panel.filterEditor->TestName(L"Fresh draft");
                const auto beforeLateSave = g_latestFiltersRequestId;
                ApplyResponse(R"({"id":1,"op":"filtersSave","data":{"items":[]}})");
                winrt::check_hresult(g_panel.filterEditor->IsOpen() && g_panel.filterEditor->TestName() == L"Fresh draft" &&
                    g_latestFiltersRequestId > beforeLateSave && requestAt(previewRequests.size() - 1).GetNamedString(L"op") == L"filtersList" ? S_OK : E_FAIL);
                g_panel.filterEditor->Hide(); co_await NextNativeFrame();
                ApplyFilters(JsonArray{});
            }
            currentStage = 93;
            {
                using namespace winrt::Windows::Data::Json;
                using namespace winrt::Microsoft::UI::Xaml::Controls;
                g_tagIds = {7}; g_tagNames = {L"Work"}; RebuildTagFilter();
                const auto filters = JsonArray::Parse(LR"([{"id":"images","name":"Images","filter":{"itemType":"Image"}},{"id":"notes","name":"Notes","filter":{}}])");
                ApplyFilters(filters);
                ApplyResponse(R"({"op":"tabOrderChanged","data":{"order":["record:7","notes","images"]}})");
                winrt::check_hresult(g_dynamicIds == std::vector<std::wstring>{L"record:7", L"notes", L"images"} ? S_OK : E_FAIL);
                g_panel.customTabs.SelectedItem(DynamicTab(L"record:7"));
                const auto historyRequest = g_latestHistoryRequestId;
                SaveTabDrop(L"images", L"record:7");
                const auto save = requestAt(previewRequests.size() - 1);
                winrt::check_hresult(save.GetNamedString(L"op") == L"tabOrderSave" &&
                    save.GetNamedString(L"sourceId") == L"images" && save.GetNamedString(L"targetId") == L"record:7" &&
                    save.GetNamedBoolean(L"before") && !save.HasKey(L"order") && g_selectedTagId == 7 &&
                    g_dynamicIds.front() == L"record:7" ? S_OK : E_FAIL);
                JsonObject failure; failure.Insert(L"id", save.GetNamedValue(L"id"));
                failure.Insert(L"op", JsonValue::CreateStringValue(L"tabOrderSave"));
                failure.Insert(L"error", JsonValue::CreateStringValue(L"Synthetic write failure"));
                ApplyResponse(winrt::to_string(failure.Stringify()));
                winrt::check_hresult(!g_tabOrderSaveRequest && g_dynamicIds.front() == L"record:7" ? S_OK : E_FAIL);
                SaveTabDrop(L"images", L"record:7");
                const auto retry = requestAt(previewRequests.size() - 1);
                const auto oldRead = g_tabOrderLoadRequest;
                ApplyResponse(R"({"op":"tabOrderChanged","data":{"order":["images","record:7","notes"]}})");
                JsonObject accepted = JsonObject::Parse(LR"({"op":"tabOrderSave","data":{"order":["record:7","images","notes"]}})");
                accepted.Insert(L"id", retry.GetNamedValue(L"id")); ApplyResponse(winrt::to_string(accepted.Stringify()));
                JsonObject stale = JsonObject::Parse(LR"({"op":"tabOrderLoad","data":{"order":["notes","images"]}})");
                stale.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(oldRead)));
                ApplyResponse(winrt::to_string(stale.Stringify()));
                winrt::check_hresult(g_dynamicIds.front() == L"images" && g_selectedTagId == 7 &&
                    g_panel.customTabs.SelectedItem() == DynamicTab(L"record:7") &&
                    g_latestHistoryRequestId == historyRequest ? S_OK : E_FAIL);
                NavigatePreview(1, true);
                winrt::check_hresult(g_selectedFilterId == L"notes" ? S_OK : E_FAIL);
                co_await NextNativeFrame();
                currentStage = 94;
                ShowFilterEditor(g_customFilters.back()); co_await NextNativeFrame();
                g_panel.filterEditor->TestName(L"Unsaved draft");
                ApplyFilters(filters); co_await NextNativeFrame();
                winrt::check_hresult(g_panel.filterEditor->IsOpen() && g_panel.filterEditor->TestName() == L"Unsaved draft" ? S_OK : E_FAIL);
                g_panel.filterEditor->Hide(); co_await NextNativeFrame();
                ShowRecordTagEditor(7); co_await NextNativeFrame();
                g_panel.recordTagEditor->TestName(L"Unsaved tag");
                RebuildTagFilter(); co_await NextNativeFrame();
                winrt::check_hresult(g_panel.recordTagEditor->IsOpen() && g_panel.recordTagEditor->TestName() == L"Unsaved tag" ? S_OK : E_FAIL);
                g_panel.recordTagEditor->Hide(); co_await NextNativeFrame();
                g_tabOrder.clear(); g_tabOrderLoadRequest = 0; g_tagIds.clear(); g_tagNames.clear();
                SelectBuiltinCategory(0, false); RebuildTagFilter(); ApplyFilters(JsonArray{});
            }
            currentStage = 95;
            {
                using namespace winrt::Microsoft::UI::Xaml;
                using namespace winrt::Microsoft::UI::Xaml::Controls;
                SetQueueViewActive(true);
                g_panel.queueView->SetState(winrt::Windows::Data::Json::JsonObject::Parse(
                    LR"({"revision":99,"busy":false,"items":[{"hash":"fresh-activation"}]})"));
                co_await NextNativeFrame();
                const auto menuButton = rows.Children().GetAt(0).as<Border>().Child().as<Grid>().Children().GetAt(0).as<Button>();
                const auto menu = menuButton.ContextFlyout().as<MenuFlyout>();
                menu.ShowAt(menuButton); co_await NextNativeFrame();
                winrt::check_hresult(menu.IsOpen() ? S_OK : E_FAIL);
                SetQueueViewActive(false); SetQueueViewActive(true);
                for (int frame = 0; frame < 30 && menu.IsOpen(); ++frame) co_await NextNativeFrame();
                winrt::check_hresult(!menu.IsOpen() ? S_OK : E_FAIL);
                const auto clear = queueRoot.Children().GetAt(0).as<Grid>().Children().GetAt(2)
                    .as<StackPanel>().Children().GetAt(2).as<Button>();
                winrt::check_hresult(Automation::AutomationProperties::GetAutomationId(clear) == L"queue-clear" ? S_OK : E_FAIL);
                const auto beforeClear = previewRequests.size();
                Automation::Peers::FrameworkElementAutomationPeer::CreatePeerForElement(clear)
                    .GetPattern(Automation::Peers::PatternInterface::Invoke).as<Automation::Provider::IInvokeProvider>().Invoke();
                co_await NextNativeFrame();
                winrt::check_hresult(!clear.IsEnabled() ? S_OK : E_FAIL);
                SetQueueViewActive(false);
                SetQueueViewActive(true);
                co_await NextNativeFrame();
                winrt::check_hresult(clear.IsEnabled() && rows.Children().Size() == 1 ? S_OK : E_FAIL);
                for (auto index = beforeClear; index < previewRequests.size(); ++index)
                    winrt::check_hresult(requestAt(index).GetNamedString(L"op") != L"queueClear" ? S_OK : E_FAIL);
                SetQueueViewActive(false);
            }
            currentStage = 96;
            SetVisible(true, false);
            DismissFeedback();
            ApplyResponse(R"({"id":0,"op":"captureRejected","data":{}})");
            winrt::check_hresult(g_panel.feedback.IsOpen() &&
                g_panel.feedback.Severity() == InfoBarSeverity::Warning &&
                g_panel.feedback.IsClosable() && !g_feedbackTimer.IsRunning() ? S_OK : E_FAIL);
            SetVisible(false);
            ApplyResponse(R"({"id":0,"op":"captureRejected","data":{}})");
            winrt::check_hresult(!g_panel.feedback.IsOpen() ? S_OK : E_FAIL);
            SetVisible(true, false);
            winrt::check_hresult(!g_panel.feedback.IsOpen() ? S_OK : E_FAIL);
            co_await vpaste::winui::TestAppActionsControls(g_panel.root, currentStage);
            currentStage = 105;
            ApplyResponse(R"({"id":0,"op":"appState","data":{"developerMode":true,"update":{"revision":100,"status":"ready","portable":false,"source":"direct","availableVersion":"1.7.1"}}})");
            co_await NextNativeFrame();
            winrt::check_hresult(g_panel.appActions->ToolsButton().Visibility() == Visibility::Visible &&
                g_panel.appActions->UpdateButton().IsEnabled() &&
                MainInputArea(g_panel.appActions->UpdateButton()) == vpaste::winui::InputArea::Other ? S_OK : E_FAIL);
            Automation::Peers::FrameworkElementAutomationPeer::CreatePeerForElement(g_panel.appActions->UpdateButton())
                .GetPattern(Automation::Peers::PatternInterface::Invoke).as<Automation::Provider::IInvokeProvider>().Invoke();
            co_await NextNativeFrame();
            vpaste::winui::MainKeyInput blockedSearch;
            blockedSearch.key = 'F'; blockedSearch.control = true; blockedSearch.area = vpaste::winui::InputArea::History;
            winrt::check_hresult(g_panel.appActions->ModalOpen() && !HandleMainKey(blockedSearch) &&
                !HandlePreviewKey(VirtualKey::Space, false, false, false, false) ? S_OK : E_FAIL);
            SetVisible(false);
            SetVisible(true, false);
            const auto modalDeadline = std::chrono::steady_clock::now() + std::chrono::seconds(3);
            while (g_panel.appActions->ModalOpen() && std::chrono::steady_clock::now() < modalDeadline)
                co_await NextNativeFrame();
            winrt::check_hresult(!g_panel.appActions->ModalOpen() ? S_OK : E_FAIL);
            currentStage = 106;
            const auto statusWidth = g_panel.root.Width();
            const auto statusSearch = g_panel.search.Visibility();
            for (const auto width : {640.0, 960.0}) {
                g_panel.root.Width(width); UpdateSearchWidth();
                g_panel.search.Visibility(Visibility::Visible); co_await NextNativeFrame();
                g_panel.root.UpdateLayout();
                winrt::check_hresult(g_panel.commands.ActualWidth() <= width - kHeaderInset * 2 + 1 &&
                    g_panel.searchField.ActualWidth() >= 120 ? S_OK : E_FAIL);
            }
            g_panel.root.Width(statusWidth); UpdateSearchWidth(); g_panel.search.Visibility(statusSearch);
            ApplyResponse(R"({"id":0,"op":"updateStateChanged","data":{"revision":101,"status":"disabled","portable":false}})");
            {
                Border fixture; fixture.Width(360); fixture.Height(448);
                g_panel.root.Children().Append(fixture);
                co_await vpaste::winui::TestQueueUndoExpiryControls(fixture, currentStage);
                std::uint32_t fixtureIndex = 0;
                if (g_panel.root.Children().IndexOf(fixture, fixtureIndex)) g_panel.root.Children().RemoveAt(fixtureIndex);
            }
            // Opening a menu/search cancels a pending hover. Returning to the
            // same card at the same pointer position must be able to re-arm it.
            g_hoverPosition = winrt::Windows::Foundation::Point{12, 18};
            g_hoverHash = L"hover-rearm";
            CancelHoverPreview();
            winrt::check_hresult(!g_hoverPosition && g_hoverHash.empty() ? S_OK : E_FAIL);
            vpaste::winui::TestHoverPreview(currentStage);
            {
                Border fixture; fixture.Width(360); fixture.Height(448);
                g_panel.root.Children().Append(fixture);
                co_await vpaste::winui::TestQueueFocusContinuityControls(fixture, currentStage);
                std::uint32_t fixtureIndex = 0;
                if (g_panel.root.Children().IndexOf(fixture, fixtureIndex)) g_panel.root.Children().RemoveAt(fixtureIndex);
            }
            {
                currentStage = 110;
                auto original = std::move(g_panel.hoverPreview);
                g_panel.hoverPreview = std::make_unique<vpaste::winui::HoverPreview>(
                    [](auto const &op, auto const &hash) { (void)SendRequest(op.c_str(), hash); }, [] { return true; });
                g_panel.hoverPreview->Enter(L"hover-escape", L"Text"); g_panel.hoverPreview->TestShow();
                const auto beforeHoverEscape = previewRequests.size();
                (void)SendRequest(L"dismiss");
                winrt::check_hresult(previewRequests.size() == beforeHoverEscape + 2 &&
                    requestAt(beforeHoverEscape).GetNamedString(L"op") == L"dismiss" &&
                    requestAt(beforeHoverEscape + 1).GetNamedString(L"op") == L"hoverDismiss" &&
                    !g_panel.hoverPreview->TestPending() ? S_OK : E_FAIL);
                currentStage = 111;
                const auto originalQuery = g_panel.search.Text();
                g_panel.hoverPreview->Enter(L"old-search-result", L"Text");
                g_panel.search.Text(L"hover-cancellation-regression");
                winrt::check_hresult(!g_panel.hoverPreview->TestPending() &&
                    requestAt(previewRequests.size() - 1).GetNamedString(L"op") == L"hoverDismiss" ? S_OK : E_FAIL);
                g_panel.search.Text(originalQuery); g_searchTimer.Stop();
                g_panel.hoverPreview = std::move(original);
            }
            currentStage = 112;
            {
                using namespace winrt::Microsoft::UI::Xaml;
                using namespace winrt::Microsoft::UI::Xaml::Controls;
                using namespace winrt::Windows::Data::Json;
                SetQueueViewActive(false);
                if (g_queueSelectionMode) ToggleQueueSelectionMode(false);
                SetQueueViewActive(true);
                winrt::check_hresult(g_queueSelectionMode && g_panel.history.SelectionMode() ==
                    ListViewSelectionMode::Multiple ? S_OK : E_FAIL);
                RequestHistory();
                JsonObject response = JsonObject::Parse(LR"({"op":"query","data":{"items":[{"hash":"batch-one","itemType":"Text"},{"hash":"batch-two","itemType":"Text"}],"hasMore":false}})");
                response.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(g_latestHistoryRequestId)));
                ApplyResponse(winrt::to_string(response.Stringify()));
                g_panel.history.SelectedItems().Append(g_panel.history.Items().GetAt(0));
                co_await NextNativeFrame();
                Automation::Peers::FrameworkElementAutomationPeer::CreatePeerForElement(g_panel.queueAdd)
                    .GetPattern(Automation::Peers::PatternInterface::Invoke).as<Automation::Provider::IInvokeProvider>().Invoke();
                co_await NextNativeFrame();
                const auto first = requestAt(previewRequests.size() - 1);
                winrt::check_hresult(first.GetNamedString(L"op") == L"queueAdd" &&
                    first.GetNamedArray(L"hashes").Size() == 1 && first.GetNamedArray(L"hashes").GetStringAt(0) == L"batch-one" &&
                    !g_panel.queueAdd.IsEnabled() ? S_OK : E_FAIL);
                currentStage = 113;
                auto added = JsonObject::Parse(LR"({"op":"queueAdd","data":{"revision":500,"active":true,"busy":false,"items":[{"hash":"batch-one"}]}})");
                added.Insert(L"id", first.GetNamedValue(L"id"));
                ApplyResponse(winrt::to_string(added.Stringify()));
                winrt::check_hresult(g_queueSelectionMode && g_queueSelectedHashes.empty() &&
                    g_panel.history.SelectedItems().Size() == 0 && !g_panel.queueAdd.IsEnabled() ? S_OK : E_FAIL);
                g_panel.history.SelectedItems().Append(g_panel.history.Items().GetAt(1));
                winrt::check_hresult(g_queueSelectedHashes == std::vector<std::wstring>{L"batch-two"} &&
                    g_panel.queueAdd.IsEnabled() ? S_OK : E_FAIL);
                SetQueueViewActive(false);
                winrt::check_hresult(!g_queueSelectionMode ? S_OK : E_FAIL);

                currentStage = 114;
                std::uint64_t attempts = 0;
                bool throwRequest = false;
                vpaste::winui::TagManager rejected([&](auto const &, auto, auto const &) -> std::uint64_t {
                    ++attempts;
                    if (throwRequest) winrt::throw_hresult(E_ACCESSDENIED);
                    return 0;
                }, [] {});
                const auto tagRoot = rejected.Root().as<Grid>();
                g_panel.xamlSource.Content(tagRoot); ResizeIsland();
                co_await NextNativeFrame();
                const auto addRow = tagRoot.Children().GetAt(1).as<Grid>();
                const auto name = addRow.Children().GetAt(1).as<TextBox>();
                const auto add = addRow.Children().GetAt(2).as<Button>();
                name.Text(L"Keep this draft");
                co_await NextNativeFrame();
                rejected.Refresh();
                co_await NextNativeFrame();
                winrt::check_hresult(name.IsEnabled() && add.IsEnabled() && name.Text() == L"Keep this draft" &&
                    attempts == 1 && tagRoot.Children().GetAt(3).as<InfoBar>().IsOpen() ? S_OK : E_FAIL);
                throwRequest = true;
                rejected.Refresh();
                winrt::check_hresult(attempts == 2 && name.IsEnabled() && add.IsEnabled() &&
                    name.Text() == L"Keep this draft" && tagRoot.Children().GetAt(3).as<InfoBar>().IsOpen() ? S_OK : E_FAIL);
                g_panel.xamlSource.Content(g_panel.dockHost); ResizeIsland();
                co_await NextNativeFrame();

                currentStage = 115;
                SetQueueViewActive(true);
                const auto originalWidth = g_panel.root.Width();
                const bool originalLanguage = vpaste::winui::translations.empty();
                for (const bool english : {false, true}) {
                    WindowProc(g_panel.window, kSetLanguage, english, 0);
                    for (const double width : {640.0, 960.0}) {
                        g_panel.root.Width(width);
                        const auto rootHeight = static_cast<float>(g_panel.root.ActualHeight());
                        g_panel.root.Measure({static_cast<float>(width), rootHeight});
                        g_panel.root.Arrange({0.0f, 0.0f, static_cast<float>(width), rootHeight});
                        g_panel.root.UpdateLayout();
                        co_await NextNativeFrame();
                        g_panel.root.UpdateLayout();
                        const auto bounds = g_panel.selectionBar.TransformToVisual(g_panel.root).TransformBounds(
                            {0, 0, static_cast<float>(g_panel.selectionBar.ActualWidth()), static_cast<float>(g_panel.selectionBar.ActualHeight())});
                        const auto margin = g_panel.selectionBar.Margin();
                        const bool fits = g_panel.selectionBar.IsLoaded() &&
                            g_panel.selectionBar.HorizontalAlignment() == HorizontalAlignment::Center &&
                            g_panel.selectionBar.ActualWidth() + margin.Left + margin.Right <= width &&
                            bounds.Y >= kHeaderHeight &&
                            bounds.Y + bounds.Height <= g_panel.root.ActualHeight() && g_panel.queueAdd.ActualWidth() >= 32 &&
                            g_panel.cancelSelection.ActualWidth() >= 32 && g_panel.selectionCount.Text() == L"0" &&
                            g_panel.selectionTitle.Text() == Text(L"Select items to add to the queue") &&
                            winrt::unbox_value<winrt::hstring>(g_panel.queueAdd.Content()) == (english ? L"Add 0 items" : L"加入 0 项");
                        if (!fits) std::fprintf(stderr,
                            "WinUI selection-bar bounds: english=%d width=%.1f root=%.1fx%.1f bounds=%.1f,%.1f %.1fx%.1f buttons=%.1f/%.1f count=%ls\n",
                            english, width, g_panel.root.ActualWidth(), g_panel.root.ActualHeight(),
                            bounds.X, bounds.Y, bounds.Width, bounds.Height,
                            g_panel.queueAdd.ActualWidth(), g_panel.cancelSelection.ActualWidth(),
                            g_panel.selectionCount.Text().c_str());
                        winrt::check_hresult(fits ? S_OK : E_FAIL);
                        g_panel.history.SelectedItems().Append(g_panel.history.Items().GetAt(0));
                        g_panel.root.UpdateLayout();
                        co_await NextNativeFrame();
                        const bool addHit = OwnsNativePointer(g_panel.queueAdd);
                        const bool cancelHit = OwnsNativePointer(g_panel.cancelSelection);
                        const auto centerY = [](FrameworkElement const &element) {
                            return element.TransformToVisual(g_panel.root).TransformPoint({0, static_cast<float>(element.ActualHeight()) / 2}).Y;
                        };
                        const bool centered = g_panel.selectionTitle.VerticalAlignment() == VerticalAlignment::Center &&
                            g_panel.selectionCount.VerticalAlignment() == VerticalAlignment::Center &&
                            std::abs(centerY(g_panel.selectionTitle) - centerY(g_panel.queueAdd)) < 1 &&
                            std::abs(centerY(g_panel.selectionCount) - centerY(g_panel.queueAdd)) < 1;
                        std::fprintf(stderr, "WinUI queue pointer regression: english=%d width=%.0f enabled=%d add=%d cancel=%d centered=%d\n",
                            english, width, g_panel.queueAdd.IsEnabled(), addHit, cancelHit, centered);
                        winrt::check_hresult(g_panel.queueAdd.IsEnabled() && addHit && cancelHit && centered ? S_OK : E_FAIL);
                        winrt::check_hresult(OwnsNativePointer(g_panel.selectionBar) ? S_OK : E_FAIL);
                        vpaste::winui::FadeFeedback(g_panel.selectionBar, false);
                        ApplyRowTheme(true);
                        winrt::check_hresult(g_panel.selectionBar.Opacity() == 1 && !g_panel.selectionBar.Shadow() &&
                            OwnsNativePointer(g_panel.queueAdd) && OwnsNativePointer(g_panel.cancelSelection) ? S_OK : E_FAIL);
                        ApplyRowTheme(false);
                        for (auto &row : g_panel.rows) row.pointerOver = true;
                        ApplyRowTheme();
                        winrt::check_hresult(g_panel.selectionBar.Shadow() && OwnsNativePointer(g_panel.queueAdd) &&
                            OwnsNativePointer(g_panel.cancelSelection) ? S_OK : E_FAIL);
                        for (auto &row : g_panel.rows) row.pointerOver = false;
                        ApplyRowTheme();
                        ShowFeedback(L"Synthetic closable feedback", true);
                        g_panel.root.UpdateLayout();
                        co_await NextNativeFrame(); co_await NextNativeFrame();
                        const auto close = FindHistoryChild<Button>(g_panel.feedback);
                        winrt::check_hresult(close && close.IsEnabled() && OwnsNativePointer(close) ? S_OK : E_FAIL);
                        DismissFeedback();
                        g_panel.history.SelectedItems().Clear();
                    }
                }
                SetQueueViewActive(false);
                g_panel.root.Width(originalWidth);
                WindowProc(g_panel.window, kSetLanguage, originalLanguage, 0);
                currentStage = 116;
                winrt::check_hresult(g_panel.addTag.Flyout().Placement() == Controls::Primitives::FlyoutPlacementMode::TopEdgeAlignedLeft &&
                    !g_panel.addTag.Flyout().ShouldConstrainToRootBounds() &&
                    g_panel.addTag.Flyout().as<MenuFlyout>().Items().Size() == 2 &&
                    g_panel.header.ColumnDefinitions().Size() == 3 ? S_OK : E_FAIL);
                winrt::check_hresult(g_panel.header.BorderThickness().Bottom == 0 &&
                    g_panel.headerDivider.Height() == 1 && g_panel.headerDivider.VerticalAlignment() == VerticalAlignment::Bottom ? S_OK : E_FAIL);
                co_await NextNativeFrame();
                for (const FrameworkElement &button : {FrameworkElement{g_panel.searchButton}, FrameworkElement{g_panel.addTag},
                         FrameworkElement{g_panel.queueOpen}, FrameworkElement{g_panel.settings}})
                    winrt::check_hresult(OwnsNativePointer(button) ? S_OK : E_FAIL);
            }
            wchar_t artifactDirectory[MAX_PATH]{};
            const auto artifactLength = GetEnvironmentVariableW(L"VPASTE_WINUI_ARTIFACT_DIR", artifactDirectory, MAX_PATH);
            if (artifactLength > 0) {
                currentStage = 30;
                winrt::check_hresult(artifactLength < MAX_PATH ? S_OK : E_INVALIDARG);
                const auto folder = co_await winrt::Windows::Storage::StorageFolder::GetFolderFromPathAsync(artifactDirectory);
                DismissFeedback();
                ConfigureAcrylicBackdrop(false);
                for (const bool english : {false, true}) {
                    const auto suffix = english ? L"-dark-en.png" : L"-light-zh.png";
                    WindowProc(g_panel.window, kSetLanguage, english, 0);
                    WindowProc(g_panel.window, kSetTheme, english ? 2 : 1, 0);
                    g_tagIds = {1, 2};
                    g_tagNames = english ? std::vector<std::wstring>{L"Work", L"Design"}
                        : std::vector<std::wstring>{L"工作", L"设计"};
                    g_tabOrder = {L"record:1", L"photos", L"record:2", L"notes"};
                    RebuildTagFilter();
                    ApplyFilters(winrt::Windows::Data::Json::JsonArray::Parse(english
                        ? LR"([{"id":"photos","name":"Photos","filter":{"itemType":"Image"}},{"id":"notes","name":"Notes","filter":{}}])"
                        : LR"([{"id":"photos","name":"照片","filter":{"itemType":"Image"}},{"id":"notes","name":"笔记","filter":{}}])"));
                    auto sampleHistory = winrt::Windows::Data::Json::JsonObject::Parse(LR"({"op":"query","data":{"items":[
                        {"hash":"sample-notes","itemType":"Text","previewText":"会议备忘 / Meeting notes\n\n确认原生界面布局\n整理本周设计参考\n同步交互与键盘操作","appSource":"Notepad","favorite":true,"tags":[{"id":1,"name":"工作"}]},
                        {"hash":"sample-image","itemType":"Image","previewText":"设计参考.png","appSource":"Photos"},
                        {"hash":"sample-link","itemType":"Link","previewText":"Fluent Design\nhttps://fluent2.microsoft.design","appSource":"Microsoft Edge"},
                        {"hash":"sample-file","itemType":"File","previewText":"Design specification.pdf\nRelease notes.md\nREADME.md","appSource":"File Explorer"},
                        {"hash":"sample-color","itemType":"Color","previewText":"#0B86FF","appSource":"Figma"},
                        {"hash":"sample-long","itemType":"TextFile","previewText":"A clipboard shelf that stays out of the way.\n\nUse your keyboard to find, preview and paste saved content.","appSource":"Visual Studio Code"}
                    ],"hasMore":false}})");
                    RequestHistory();
                    sampleHistory.Insert(L"id", winrt::Windows::Data::Json::JsonValue::CreateNumberValue(static_cast<double>(g_latestHistoryRequestId)));
                    ApplyResponse(winrt::to_string(sampleHistory.Stringify()));
                    co_await AwaitHistoryOffset(0);
                    const auto fixtureNow = static_cast<std::uint64_t>(std::chrono::duration_cast<std::chrono::milliseconds>(
                        std::chrono::system_clock::now().time_since_epoch()).count());
                    const wchar_t *headerColors[] = {L"#1687BF", L"#16B46A", L"#D43B31", L"#CC9900", L"#2196F3", L"#217344"};
                    std::vector<winrt::Windows::Data::Json::JsonObject> sampleDetails;
                    for (std::size_t index = 0; index < g_panel.rows.size(); ++index) {
                        auto &visual = g_panel.rows[index];
                        visual.time.Text(FormatCardTime(fixtureNow - (index + 1) * 60000, fixtureNow));
                        winrt::Windows::Data::Json::JsonObject metadata;
                        metadata.Insert(L"hash", winrt::Windows::Data::Json::JsonValue::CreateStringValue(g_hashes[index]));
                        metadata.Insert(L"titleColor", winrt::Windows::Data::Json::JsonValue::CreateStringValue(headerColors[index]));
                        const std::wstring iconPath = std::wstring{folder.Path()} + L"\\" + g_hashes[index] + L".png";
                        if (GetFileAttributesW(iconPath.c_str()) != INVALID_FILE_ATTRIBUTES) {
                            metadata.Insert(L"appIconPath", winrt::Windows::Data::Json::JsonValue::CreateStringValue(iconPath));
                        }
                        const std::wstring imagePath = std::wstring{folder.Path()} + L"\\sample preview #100%.png";
                        if (visual.itemType == L"Image" && GetFileAttributesW(imagePath.c_str()) != INVALID_FILE_ATTRIBUTES) {
                            metadata.Insert(L"assetPath", winrt::Windows::Data::Json::JsonValue::CreateStringValue(imagePath));
                            metadata.Insert(L"dimensions", winrt::Windows::Data::Json::JsonValue::CreateStringValue(L"1024 × 1024"));
                            metadata.Insert(L"media", winrt::Windows::Data::Json::JsonObject::Parse(LR"({"width":1024,"height":1024})"));
                        }
                        if (index == 0) {
                            metadata.Insert(L"isRichText", winrt::Windows::Data::Json::JsonValue::CreateBooleanValue(true));
                            metadata.Insert(L"rich", winrt::Windows::Data::Json::JsonObject::Parse(LR"({"darkCanvas":false,"blocks":[{"runs":[{"text":"会议备忘 / Meeting notes\n","bold":true,"size":16},{"text":"确认原生界面布局\n","foreground":{"r":22,"g":135,"b":191}},{"text":"同步交互与键盘操作\n","backgroundColor":{"r":255,"g":238,"b":160}}],"rows":[]},{"runs":[],"rows":[[[{"text":"页面 / View","bold":true}],[{"text":"状态 / Status","bold":true}]],[[{"text":"主面板"}],[{"text":"开发中"}]]]}]})"));
                        } else if (visual.itemType == L"Link") {
                            metadata.Insert(L"displayTitle", winrt::Windows::Data::Json::JsonValue::CreateStringValue(L"Fluent Design guidelines"));
                            metadata.Insert(L"displaySubtitle", winrt::Windows::Data::Json::JsonValue::CreateStringValue(L"https://fluent2.microsoft.design"));
                            if (GetFileAttributesW(imagePath.c_str()) != INVALID_FILE_ATTRIBUTES) {
                                metadata.Insert(L"assetPath", winrt::Windows::Data::Json::JsonValue::CreateStringValue(imagePath));
                                metadata.Insert(L"imageKind", winrt::Windows::Data::Json::JsonValue::CreateStringValue(L"icon"));
                            }
                        } else if (visual.itemType == L"File") {
                            metadata.Insert(L"fileCount", winrt::Windows::Data::Json::JsonValue::CreateNumberValue(3));
                            metadata.Insert(L"displaySubtitle", winrt::Windows::Data::Json::JsonValue::CreateStringValue(L"Design specification.pdf\nRelease notes.md\nREADME.md"));
                            metadata.Insert(L"filePresentation", winrt::Windows::Data::Json::JsonArray::Parse(
                                winrt::to_hstring(fileFixtures)).GetObjectAt(6));
                        }
                        winrt::Windows::Data::Json::JsonObject detail;
                        g_panel.cardRequested[index] = true;
                        if (!visual.cardRequestId) RequestCardDetails(g_hashes[index]);
                        detail.Insert(L"id", winrt::Windows::Data::Json::JsonValue::CreateNumberValue(static_cast<double>(visual.cardRequestId)));
                        detail.Insert(L"op", winrt::Windows::Data::Json::JsonValue::CreateStringValue(L"card"));
                        detail.Insert(L"data", metadata);
                        ApplyResponse(winrt::to_string(detail.Stringify()));
                        sampleDetails.push_back(detail);
                    }
                    g_panel.root.Width(1480);
                    g_panel.root.Height(kPanelHeight);
                    g_panel.root.Measure({1480, static_cast<float>(kPanelHeight)});
                    g_panel.root.Arrange({0, 0, 1480, static_cast<float>(kPanelHeight)});
                    co_await CaptureNativeView(g_panel.root, folder, winrt::hstring{L"history"} + suffix);
                    SetQueueViewActive(true);
                    g_panel.history.SelectedItems().Append(g_panel.history.Items().GetAt(0));
                    g_panel.history.SelectedItems().Append(g_panel.history.Items().GetAt(1));
                    co_await CaptureNativeView(g_panel.root, folder, winrt::hstring{L"history-selection"} + suffix);
                    const auto fullWidth = g_panel.root.Width();
                    g_panel.root.Width(640);
                    co_await CaptureNativeView(g_panel.root, folder, winrt::hstring{L"history-selection-narrow"} + suffix);
                    g_panel.root.Width(fullWidth);
                    SetQueueViewActive(false);
                    ShowAltHints(true);
                    co_await CaptureNativeView(g_panel.root, folder, winrt::hstring{L"history-shortcuts"} + suffix);
                    auto runtime = winrt::Windows::Data::Json::JsonObject::Parse(
                        LR"({"op":"appState","data":{"developerMode":true,"update":{"status":"ready","portable":false,"source":"direct","availableVersion":"1.7.1"}}})");
                    auto updateState = runtime.GetNamedObject(L"data").GetNamedObject(L"update");
                    updateState.Insert(L"revision", winrt::Windows::Data::Json::JsonValue::CreateNumberValue(english ? 104 : 102));
                    ApplyResponse(winrt::to_string(runtime.Stringify()));
                    ShowAltHints(false);
                    co_await CaptureNativeView(g_panel.root, folder, winrt::hstring{L"history-app-status"} + suffix);
                    Automation::Peers::FrameworkElementAutomationPeer::CreatePeerForElement(g_panel.appActions->UpdateButton())
                        .GetPattern(Automation::Peers::PatternInterface::Invoke).as<Automation::Provider::IInvokeProvider>().Invoke();
                    co_await NextNativeFrame();
                    winrt::check_hresult(g_panel.appActions->ModalOpen() ? S_OK : E_FAIL);
                    co_await CaptureNativeView(g_panel.appActions->TestDialog(), folder, winrt::hstring{L"update-confirmation"} + suffix);
                    g_panel.appActions->Deactivate();
                    for (int frame = 0; frame < 30 && !g_panel.appActions->UpdateButton().IsEnabled(); ++frame) co_await NextNativeFrame();
                    updateState.Insert(L"revision", winrt::Windows::Data::Json::JsonValue::CreateNumberValue(english ? 105 : 103));
                    updateState.Insert(L"status", winrt::Windows::Data::Json::JsonValue::CreateStringValue(L"disabled"));
                    ApplyResponse(winrt::to_string(runtime.Stringify()));
                    ShowAltHints(false);
                    const auto sampleImage = g_panel.rows[1].image.Source().try_as<Media::Imaging::BitmapImage>();
                    if (sampleImage) winrt::check_hresult(sampleImage.PixelWidth() > 0 &&
                        g_panel.rows[1].contentIcon.Visibility() == Visibility::Collapsed ? S_OK : E_FAIL);
                    co_await CaptureNativeView(g_panel.root, folder, winrt::hstring{L"history-ready"} + suffix);
                    sampleHistory.GetNamedObject(L"data").Insert(L"highlightTerms",
                        winrt::Windows::Data::Json::JsonArray::Parse(LR"(["原生","Design","clipboard"])") );
                    RequestHistory();
                    sampleHistory.Insert(L"id", winrt::Windows::Data::Json::JsonValue::CreateNumberValue(static_cast<double>(g_latestHistoryRequestId)));
                    ApplyResponse(winrt::to_string(sampleHistory.Stringify()));
                    co_await AwaitHistoryOffset(0);
                    for (std::size_t index = 0; index + 1 < sampleDetails.size(); ++index) {
                        g_panel.cardRequested[index] = true;
                        if (!g_panel.rows[index].cardRequestId) RequestCardDetails(g_hashes[index]);
                        sampleDetails[index].Insert(L"id", winrt::Windows::Data::Json::JsonValue::CreateNumberValue(
                            static_cast<double>(g_panel.rows[index].cardRequestId)));
                        const auto metadata = sampleDetails[index].GetNamedObject(L"data");
                        if (index == 1) {
                            metadata.Insert(L"assetPath", winrt::Windows::Data::Json::JsonValue::CreateStringValue(L""));
                            metadata.Insert(L"dimensions", winrt::Windows::Data::Json::JsonValue::CreateStringValue(L"24000 × 16000"));
                            metadata.Insert(L"media", winrt::Windows::Data::Json::JsonObject::Parse(
                                LR"({"format":"PNG","width":24000,"height":16000,"sourceBytes":536870912,"previewLimited":true})"));
                        } else if (index == 2) metadata.Insert(L"mediaError",
                            winrt::Windows::Data::Json::JsonValue::CreateStringValue(L"Synthetic missing thumbnail"));
                        ApplyResponse(winrt::to_string(sampleDetails[index].Stringify()));
                    }
                    g_panel.cardRequested.back() = true;
                    RequestCardDetails(g_hashes.back());
                    co_await CaptureNativeView(g_panel.root, folder, winrt::hstring{L"history-content"} + suffix);
                    SetQueueViewActive(true);
                    auto sampleQueue = winrt::Windows::Data::Json::JsonObject::Parse(LR"({"revision":100,"busy":false,"capacity":100,"undoHash":"undo-example","items":[{"hash":"q1","itemType":"Text","previewText":"A short note ready to paste","appSource":"Notepad"},{"hash":"q2","itemType":"Link","previewText":"https://fluent2.microsoft.design","appSource":"Microsoft Edge"},{"hash":"q3","itemType":"File","previewText":"Design specification.pdf","appSource":"File Explorer"}]})");
                    // Newer than the revision 108 mutation/scroll fixtures above.
                    sampleQueue.SetNamedValue(L"revision", winrt::Windows::Data::Json::JsonValue::CreateNumberValue(english ? 1010 : 1000));
                    g_panel.queueView->SetState(sampleQueue);
                    winrt::check_hresult(queueRoot.as<Grid>().Children().GetAt(1).as<ScrollViewer>()
                        .Content().as<StackPanel>().Children().Size() == 3 ? S_OK : E_FAIL);
                    co_await CaptureNativeView(queueRoot, folder, winrt::hstring{L"queue"} + suffix);
                    sampleQueue.SetNamedValue(L"revision", winrt::Windows::Data::Json::JsonValue::CreateNumberValue(english ? 1011 : 1001));
                    sampleQueue.SetNamedValue(L"error", winrt::Windows::Data::Json::JsonObject::Parse(english
                        ? LR"({"hash":"q1","message":"Target window is unavailable"})"
                        : LR"({"hash":"q1","message":"目标窗口暂不可用"})"));
                    g_panel.queueView->SetState(sampleQueue);
                    co_await CaptureNativeView(queueRoot, folder, winrt::hstring{L"queue-error-recovery"} + suffix);
                    SetQueueViewActive(false);
                    SetTagManagerActive(true);
                    g_panel.tagManager->SetTags(winrt::Windows::Data::Json::JsonArray::Parse(
                        LR"([{"id":1,"name":"工作"},{"id":2,"name":"Design references"},{"id":3,"name":"稍后处理"}])"));
                    co_await CaptureNativeView(tagRoot, folder, winrt::hstring{L"tags"} + suffix);
                    const auto filterRoot = g_panel.filterEditor->TestLoad(
                        winrt::Windows::Data::Json::JsonObject::Parse(LR"({"id":"review-filter","name":"设计素材 / Design","filter":{"itemType":"Image","favorite":"any","relativeAmount":"7","relativeUnit":"day","appSources":["Photos"]}})"));
                    const auto sourceRequest = requestAt(previewRequests.size() - 1);
                    auto sourceResponse = winrt::Windows::Data::Json::JsonObject::Parse(LR"({"op":"filterSources","data":{"sources":[{"source":"Photos"},{"source":"Microsoft Edge"},{"source":"Visual Studio Code"}]}})");
                    sourceResponse.Insert(L"id", sourceRequest.GetNamedValue(L"id"));
                    g_panel.filterEditor->Receive(sourceResponse);
                    g_panel.filterEditor->SetTheme(english ? ElementTheme::Dark : ElementTheme::Light);
                    Border editorHost;
                    editorHost.Background(vpaste::winui::WindowCanvasBackground());
                    editorHost.Padding(vpaste::winui::UniformThickness(12));
                    editorHost.Child(filterRoot);
                    g_panel.xamlSource.Content(editorHost);
                    // A RenderTargetBitmap is clipped by its actual island.
                    // Enlarge only this synthetic host, not the product dock.
                    const auto captureDpi = GetDpiForWindow(g_panel.window);
                    RECT editorFrame{0, 0, MulDiv(360, captureDpi, 96), MulDiv(520, captureDpi, 96)};
                    winrt::check_bool(AdjustWindowRectExForDpi(&editorFrame,
                        static_cast<DWORD>(GetWindowLongPtrW(g_panel.window, GWL_STYLE)), false,
                        static_cast<DWORD>(GetWindowLongPtrW(g_panel.window, GWL_EXSTYLE)), captureDpi));
                    winrt::check_bool(SetWindowPos(g_panel.window, nullptr, 0, 0,
                        editorFrame.right - editorFrame.left, editorFrame.bottom - editorFrame.top,
                        SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE));
                    ResizeIsland();
                    co_await CaptureNativeView(editorHost, folder, winrt::hstring{L"custom-filter"} + suffix);
                    const auto filterForm = filterRoot.as<Grid>().Children().GetAt(1).as<ScrollViewer>().Content().as<StackPanel>();
                    const auto criteria = filterForm.Children().GetAt(1).as<Border>().Child().as<StackPanel>();
                    const auto sourceButton = criteria.Children().GetAt(criteria.Children().Size() - 1).as<DropDownButton>();
                    const auto sourceFlyout = sourceButton.Flyout().as<Flyout>();
                    sourceFlyout.ShowAt(sourceButton);
                    co_await NextNativeFrame(); co_await NextNativeFrame();
                    co_await CaptureNativeView(sourceFlyout.Content().as<FrameworkElement>(), folder,
                        winrt::hstring{L"filter-source-picker"} + suffix);
                    sourceFlyout.Hide(); co_await NextNativeFrame();
                    const auto recordEditor = g_panel.recordTagEditor->TestLoad(9, english ? L"📌 Work" : L"📌 工作", L"").as<StackPanel>();
                    g_panel.recordTagEditor->SetTheme(english ? ElementTheme::Dark : ElementTheme::Light);
                    Border recordHost; recordHost.Padding(vpaste::winui::UniformThickness(12));
                    recordHost.RequestedTheme(english ? ElementTheme::Dark : ElementTheme::Light);
                    recordHost.Background(vpaste::winui::WindowCanvasBackground()); recordHost.Child(recordEditor);
                    g_panel.xamlSource.Content(recordHost); ResizeIsland();
                    co_await CaptureNativeView(recordHost, folder, winrt::hstring{L"record-tag-editor"} + suffix);
                    recordHost.Child(nullptr);
                    g_panel.recordTagEditor->Hide();
                    TextBox emojiName; emojiName.MaxLength(20); emojiName.Text(L"📌 Work");
                    auto emojiTrigger = vpaste::winui::NameEmojiButton(emojiName);
                    auto emojiFlyout = emojiTrigger.Flyout().as<Flyout>();
                    const auto emojiContent = emojiFlyout.Content().as<Grid>();
                    emojiFlyout.Content(nullptr);
                    emojiContent.Children().GetAt(0).as<GridView>().SelectedItem(winrt::box_value(L"📌"));
                    Border emojiPlate; emojiPlate.Width(280); emojiPlate.Padding(vpaste::winui::UniformThickness(12));
                    emojiPlate.Background(vpaste::winui::WindowCanvasBackground()); emojiPlate.Child(emojiContent);
                    StackPanel emojiFixture; emojiFixture.Spacing(8);
                    emojiFixture.RequestedTheme(english ? ElementTheme::Dark : ElementTheme::Light);
                    emojiFixture.Children().Append(emojiName); emojiFixture.Children().Append(emojiTrigger); emojiFixture.Children().Append(emojiPlate);
                    g_panel.xamlSource.Content(emojiFixture); ResizeIsland();
                    co_await CaptureNativeView(emojiPlate, folder, winrt::hstring{L"name-emoji"} + suffix);
                    vpaste::winui::Reader sampleReader([](auto const &, auto, auto const &) { return 0u; });
                    sampleReader.SetAppearance(english ? ElementTheme::Dark : ElementTheme::Light);
                    auto readerSample = winrt::Windows::Data::Json::JsonObject::Parse(LR"({"op":"nativeReader","data":{
                        "generation":1,"kind":"text","text":"会议备忘 / Meeting notes\n\n确认原生界面布局\n整理本周设计参考\n同步交互与键盘操作\n\nA native reader that stays open while you browse.",
                        "rect":{"x":100,"y":100,"width":600,"height":360},"durationMs":0,"easing":[0.22,1,0.36,1]}})");
                    sampleReader.Receive(readerSample);
                    co_await CaptureNativeView(sampleReader.TestRoot(), folder, winrt::hstring{L"native-reader"} + suffix);
                    auto readerData = readerSample.GetNamedObject(L"data");
                    readerData.SetNamedValue(L"generation", winrt::Windows::Data::Json::JsonValue::CreateNumberValue(2));
                    readerData.SetNamedValue(L"kind", winrt::Windows::Data::Json::JsonValue::CreateStringValue(L"files"));
                    readerData.SetNamedValue(L"caption", winrt::Windows::Data::Json::JsonValue::CreateStringValue(L"Design specification.pdf"));
                    readerData.SetNamedValue(L"count", winrt::Windows::Data::Json::JsonValue::CreateNumberValue(3));
                    readerData.SetNamedValue(L"batch", winrt::Windows::Data::Json::JsonValue::CreateBooleanValue(true));
                    auto readerFile = winrt::Windows::Data::Json::JsonArray::Parse(winrt::to_hstring(fileFixtures)).GetObjectAt(6);
                    readerFile.SetNamedValue(L"path", winrt::Windows::Data::Json::JsonValue::CreateStringValue(L"C:/Design specification.pdf"));
                    readerFile.SetNamedValue(L"label", winrt::Windows::Data::Json::JsonValue::CreateStringValue(english ? L"3 files" : L"3 个文件"));
                    readerData.SetNamedValue(L"file", readerFile);
                    sampleReader.Receive(readerSample);
                    co_await CaptureNativeView(sampleReader.TestRoot(), folder, winrt::hstring{L"native-reader-files"} + suffix);
                    const auto readerImage = std::wstring{folder.Path()} + L"\\sample preview #100%.png";
                    if (GetFileAttributesW(readerImage.c_str()) != INVALID_FILE_ATTRIBUTES) {
                        readerData.SetNamedValue(L"generation", winrt::Windows::Data::Json::JsonValue::CreateNumberValue(3));
                        readerData.SetNamedValue(L"kind", winrt::Windows::Data::Json::JsonValue::CreateStringValue(L"image"));
                        readerData.SetNamedValue(L"imagePath", winrt::Windows::Data::Json::JsonValue::CreateStringValue(readerImage));
                        readerData.SetNamedValue(L"caption", winrt::Windows::Data::Json::JsonValue::CreateStringValue(L"Transparent image.png"));
                        sampleReader.Receive(readerSample);
                        for (int frame = 0; frame < 8; ++frame) co_await NextNativeFrame();
                        co_await CaptureNativeView(sampleReader.TestRoot(), folder, winrt::hstring{L"native-reader-image"} + suffix);
                    }
                    SetTagManagerActive(false);
                }
                WindowProc(g_panel.window, kSetLanguage, originalEnglish, 0);
                WindowProc(g_panel.window, kSetTheme, 0, 0);
                ConfigureAcrylicBackdrop(true);
                ApplyActiveLayout();
            }
            std::fprintf(stderr, "WinUI history: reader controls\n");
            co_await vpaste::winui::TestReaderControls(currentStage);
            std::fprintf(stderr, "WinUI history: reader complete\n");
            currentStage = 125;
            {
                auto originalHover = std::move(g_panel.hoverPreview);
                g_panel.hoverPreview = std::make_unique<vpaste::winui::HoverPreview>(
                    [](auto const &operation, auto const &hash) { (void)SendRequest(operation.c_str(), hash); },
                    [] { return true; });
                g_panel.hoverPreview->Enter(L"reader-close-fixture", L"Text");
                g_panel.hoverPreview->TestShow();
                auto sample = winrt::Windows::Data::Json::JsonObject::Parse(LR"({"op":"nativeReader","data":{
                    "generation":1000001,"kind":"text","text":"Close returns keyboard input to the dock",
                    "rect":{"x":100,"y":100,"width":600,"height":360},"durationMs":0,"easing":[0.22,1,0.36,1]}})");
                g_panel.reader->Receive(sample);
                const auto before = previewRequests.size();
                SendMessageW(reinterpret_cast<HWND>(vpaste::winui::ReaderWindowHandle()), WM_CLOSE, 0, 0);
                winrt::check_hresult(previewRequests.size() == before + 2 &&
                    requestAt(before).GetNamedString(L"op") == L"hoverDismiss" &&
                    requestAt(before + 1).GetNamedString(L"op") == L"previewClose" &&
                    g_latestPreviewRequestId == 0 ? S_OK : E_FAIL);
                g_panel.reader->Receive(winrt::Windows::Data::Json::JsonObject::Parse(
                    LR"({"op":"nativeReaderHide","data":{"generation":1000002}})"));
                g_panel.hoverPreview = std::move(originalHover);
            }
            currentStage = 126;
            ApplyResponse(R"({"id":9000001,"op":"query","data":{"items":[{"hash":"accessibility-fixture","itemType":"Text","previewText":"Native keyboard target","favorite":true}]}})");
            co_await NextNativeFrame();
            winrt::check_hresult(g_panel.rows.size() == 1 &&
                g_panel.rows.front().favoriteButton.Width() >= 24 &&
                g_panel.rows.front().favoriteButton.Height() >= 24 ? S_OK : E_FAIL);
            currentStage = 127;
            {
                const auto normal = g_panel.rows.front().header.Background().as<Media::SolidColorBrush>().Color();
                ApplyRowTheme(true);
                const auto contrast = g_panel.rows.front().header.Background().as<Media::SolidColorBrush>().Color();
                winrt::check_hresult(normal != contrast && g_panel.rows.front().time.Opacity() == 1 &&
                    g_panel.rows.front().preview.Text() == L"Native keyboard target" ? S_OK : E_FAIL);
                ApplyRowTheme(false);
                winrt::check_hresult(g_panel.rows.front().header.Background().as<Media::SolidColorBrush>().Color() == normal ? S_OK : E_FAIL);
                const auto target = g_panel.rows.front().favoriteButton;
                winrt::check_hresult(vpaste::winui::MotionTokens().GetNamedObject(L"duration").GetNamedNumber(L"fast") == 0.18 &&
                    vpaste::winui::CachedMotionTiming().durationFast == 0.18 &&
                    vpaste::winui::CachedMotionTiming().durationSlow == 0.32 &&
                    vpaste::winui::CachedMotionTiming().staggerTight == 0.018 &&
                    vpaste::winui::FadeFeedback(target, true) ? S_OK : E_FAIL);
                winrt::check_hresult(!vpaste::winui::FadeFeedback(target, false) &&
                    target.Opacity() == 1 && !target.Resources().HasKey(winrt::box_value(vpaste::winui::FeedbackAnimationResource)) ? S_OK : E_FAIL);
                UpdateQueueSelectionControls();
                winrt::check_hresult(Automation::AutomationProperties::GetLiveSetting(g_panel.selectionCount) ==
                    Automation::Peers::AutomationLiveSetting::Polite ? S_OK : E_FAIL);
            }
            currentStage = 128;
            {
                using namespace winrt::Windows::Data::Json;
                const auto started = std::chrono::steady_clock::now();
                vpaste::winui::RecordNativeResources("history-before");
                std::vector<winrt::weak_ref<Controls::Border>> retired;
                for (int cycle = 0; cycle < 6; ++cycle) {
                    JsonObject response, data;
                    JsonArray items;
                    for (int index = 0; index < 36; ++index) {
                        JsonObject item;
                        item.Insert(L"hash", JsonValue::CreateStringValue(L"resource-" + std::to_wstring(cycle) + L"-" + std::to_wstring(index)));
                        item.Insert(L"itemType", JsonValue::CreateStringValue(index % 2 ? L"Text" : L"Link"));
                        item.Insert(L"previewText", JsonValue::CreateStringValue(L"Synthetic history resource fixture"));
                        items.Append(item);
                    }
                    data.Insert(L"items", items);
                    response.Insert(L"id", JsonValue::CreateNumberValue(9000010 + cycle));
                    response.Insert(L"op", JsonValue::CreateStringValue(L"query"));
                    response.Insert(L"data", data);
                    ApplyResponse(winrt::to_string(response.Stringify()));
                    co_await NextNativeFrame();
                    winrt::check_hresult(g_panel.rows.size() == 36 ? S_OK : E_FAIL);
                    for (auto const &row : g_panel.rows) retired.push_back(winrt::make_weak(row.surface));
                }
                ApplyResponse(R"({"id":9000020,"op":"query","data":{"items":[]}})");
                for (int frame = 0; frame < 3; ++frame) co_await NextNativeFrame();
                winrt::check_hresult(g_panel.rows.empty() && std::none_of(retired.begin(), retired.end(),
                    [](auto const &row) { return static_cast<bool>(row.get()); }) ? S_OK : E_FAIL);
                vpaste::winui::RecordNativeResources("history-after-6x36-clear");
                std::printf("WinUI history 6x36 replace/clear: %.2f ms including render waits\n",
                    std::chrono::duration<double, std::milli>(std::chrono::steady_clock::now() - started).count());
            }
            currentStage = 129;
            {
                using namespace winrt::Windows::Data::Json;
                const auto started = std::chrono::steady_clock::now();
                vpaste::winui::RecordNativeResources("queue-before");
                winrt::weak_ref<FrameworkElement> released;
                {
                    vpaste::winui::QueueView queue{[](auto const &, auto const &, auto const &, auto) { return std::uint64_t{1}; }, [] {}};
                    const auto root = queue.Root().as<Controls::Grid>();
                    released = winrt::make_weak(queue.Root());
                    g_panel.xamlSource.Content(root); ResizeIsland();
                    JsonObject state;
                    JsonArray items;
                    for (int index = 0; index < 100; ++index) {
                        JsonObject item;
                        item.Insert(L"hash", JsonValue::CreateStringValue(L"queue-resource-" + std::to_wstring(index)));
                        item.Insert(L"previewText", JsonValue::CreateStringValue(L"Synthetic queue resource fixture"));
                        items.Append(item);
                    }
                    state.Insert(L"items", items);
                    for (int cycle = 0; cycle < 6; ++cycle) {
                        state.Insert(L"revision", JsonValue::CreateNumberValue(cycle + 1));
                        queue.SetState(state);
                        co_await NextNativeFrame();
                        winrt::check_hresult(root.Children().GetAt(1).as<Controls::ScrollViewer>()
                            .Content().as<Controls::StackPanel>().Children().Size() == 100 ? S_OK : E_FAIL);
                    }
                    queue.Deactivate();
                    g_panel.xamlSource.Content(g_panel.dockHost); ResizeIsland();
                }
                for (int frame = 0; frame < 3; ++frame) co_await NextNativeFrame();
                winrt::check_hresult(!released.get() ? S_OK : E_FAIL);
                vpaste::winui::RecordNativeResources("queue-after-6x100-destroy");
                std::printf("WinUI queue 6x100 refresh/destroy: %.2f ms including render waits\n",
                    std::chrono::duration<double, std::milli>(std::chrono::steady_clock::now() - started).count());
            }
            currentStage = 130;
            {
                using namespace winrt::Windows::Data::Json;
                for (std::uint32_t index = 0; index < g_panel.filter.Items().Size(); ++index) {
                    const auto expectedVisibility = index < 2
                        ? winrt::Microsoft::UI::Xaml::Visibility::Visible
                        : winrt::Microsoft::UI::Xaml::Visibility::Collapsed;
                    winrt::check_hresult(g_panel.filter.Items().GetAt(index).Visibility() ==
                        expectedVisibility ? S_OK : E_FAIL);
                }
                RequestHistory();
                JsonObject response = JsonObject::Parse(
                    LR"({"op":"query","data":{"items":[{"hash":"presenter-chrome","itemType":"Text"}],"hasMore":false}})");
                response.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(g_latestHistoryRequestId)));
                ApplyResponse(winrt::to_string(response.Stringify()));
                co_await NextNativeFrame();
                g_panel.root.UpdateLayout();
                const auto container = g_panel.history.ContainerFromIndex(0);
                const auto presenter = FindHistoryChild<winrt::Microsoft::UI::Xaml::Controls::Primitives::ListViewItemPresenter>(container);
                winrt::check_hresult(presenter && !presenter.SelectionIndicatorVisualEnabled() &&
                    presenter.SelectionCheckMarkVisualEnabled() ? S_OK : E_FAIL);
                const auto isTransparent = [](winrt::Microsoft::UI::Xaml::Media::Brush const &brush) {
                    const auto solid = brush.try_as<winrt::Microsoft::UI::Xaml::Media::SolidColorBrush>();
                    return solid && solid.Color().A == 0;
                };
                winrt::check_hresult(isTransparent(presenter.Background()) &&
                    isTransparent(presenter.PointerOverBackground()) &&
                    isTransparent(presenter.SelectedBackground()) &&
                    isTransparent(presenter.SelectedPointerOverBackground()) &&
                    isTransparent(presenter.SelectedPressedBackground()) ? S_OK : E_FAIL);
                const auto previousSelection = g_selectedHash;
                g_selectedHash = g_hashes[0];
                ApplyRowTheme(false);
                const auto thickness = g_panel.rows[0].surface.BorderThickness();
                const auto radius = g_panel.rows[0].surface.CornerRadius();
                const auto outline = g_panel.rows[0].outline;
                winrt::check_hresult(thickness.Left == 1 && thickness.Top == 1 &&
                    radius.TopLeft == kCardRadius && outline.CornerRadius().TopLeft == kCardRadius + 4 &&
                    outline.BorderThickness().Left == 2 && outline.Visibility() == Visibility::Visible ? S_OK : E_FAIL);
                currentStage = 131;
                ApplyRowTheme(true);
                const auto contrastThickness = g_panel.rows[0].surface.BorderThickness();
                winrt::check_hresult(presenter.SelectionIndicatorVisualEnabled() &&
                    presenter.SelectionCheckMarkVisualEnabled() && contrastThickness.Left == 1 &&
                    !isTransparent(presenter.SelectedBackground()) ? S_OK : E_FAIL);
                g_selectedHash = previousSelection;
                ApplyRowTheme(false);
                winrt::check_hresult(!presenter.SelectionIndicatorVisualEnabled() &&
                    isTransparent(presenter.SelectedBackground()) ? S_OK : E_FAIL);
            }
            currentStage = 132;
            {
                using namespace winrt::Windows::Data::Json;
                SetQueueViewActive(false);
                if (g_queueSelectionMode) ToggleQueueSelectionMode(false);
                RequestHistory();
                auto history = JsonObject::Parse(LR"({"op":"query","data":{"items":[{"hash":"reselected","itemType":"Text"}],"hasMore":false}})");
                history.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(g_latestHistoryRequestId)));
                ApplyResponse(winrt::to_string(history.Stringify()));
                SetQueueViewActive(true);
                g_panel.history.SelectedItems().Append(g_panel.history.Items().GetAt(0));
                AddSelectedItemsToQueue();
                const auto submitted = g_queueSelectionAddRequest;
                invoke(g_panel.cancelSelection);
                co_await NextNativeFrame();
                winrt::check_hresult(!g_queueSelectionMode ? S_OK : E_FAIL);
                ToggleQueueSelectionMode(false);
                g_panel.history.SelectedItems().Append(g_panel.history.Items().GetAt(0));
                winrt::check_hresult(g_panel.queueAdd.IsEnabled() ? S_OK : E_FAIL);
                auto added = JsonObject::Parse(LR"({"op":"queueAdd","data":{"revision":2000,"busy":false,"items":[{"hash":"reselected"}]}})");
                added.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(submitted)));
                ApplyResponse(winrt::to_string(added.Stringify()));
                std::fprintf(stderr, "WinUI canceled queue batch: selected=%zu enabled=%d\n",
                    g_queueSelectedHashes.size(), g_panel.queueAdd.IsEnabled());
                winrt::check_hresult(g_queueSelectedHashes == std::vector<std::wstring>{L"reselected"} &&
                    g_panel.queueAdd.IsEnabled() ? S_OK : E_FAIL);
                currentStage = 133;
                AddSelectedItemsToQueue();
                const auto newSubmission = g_queueSelectionAddRequest;
                auto failure = JsonObject::Parse(LR"({"op":"queueAdd","error":"Delayed canceled batch"})");
                failure.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(submitted)));
                ApplyResponse(winrt::to_string(failure.Stringify()));
                winrt::check_hresult(g_queueSelectionAdding && !g_panel.queueAdd.IsEnabled() &&
                    g_queueSelectedHashes == std::vector<std::wstring>{L"reselected"} ? S_OK : E_FAIL);
                failure.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(newSubmission)));
                ApplyResponse(winrt::to_string(failure.Stringify()));
                winrt::check_hresult(!g_queueSelectionAdding && g_panel.queueAdd.IsEnabled() &&
                    g_queueSelectedHashes == std::vector<std::wstring>{L"reselected"} ? S_OK : E_FAIL);
                currentStage = 134;
                AddSelectedItemsToQueue();
                added.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(g_queueSelectionAddRequest)));
                ApplyResponse(winrt::to_string(added.Stringify()));
                ApplyResponse(winrt::to_string(added.Stringify()));
                winrt::check_hresult(g_queueSelectionMode && g_queueSelectedHashes.empty() &&
                    !g_queueSelectionAdding && !g_panel.queueAdd.IsEnabled() ? S_OK : E_FAIL);
                currentStage = 135;
                g_panel.history.SelectedItems().Append(g_panel.history.Items().GetAt(0));
                AddSelectedItemsToQueue();
                const auto oldDatasetRequest = g_queueSelectionAddRequest;
                ApplyResponse(R"({"op":"historyReset","data":{}})");
                winrt::check_hresult(!g_queueSelectionAdding && !g_queueSelectionAddRequest &&
                    g_queueSubmittedHashes.empty() ? S_OK : E_FAIL);
                history.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(g_latestHistoryRequestId)));
                ApplyResponse(winrt::to_string(history.Stringify()));
                g_panel.history.SelectedItems().Append(g_panel.history.Items().GetAt(0));
                added.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(oldDatasetRequest)));
                ApplyResponse(winrt::to_string(added.Stringify()));
                winrt::check_hresult(g_queueSelectedHashes == std::vector<std::wstring>{L"reselected"} &&
                    g_panel.queueAdd.IsEnabled() ? S_OK : E_FAIL);
                SetQueueViewActive(false);
            }
            currentStage = 136;
            {
                using namespace winrt::Windows::Data::Json;
                const auto savedFilters = g_customFilters;
                g_customFilters.push_back(JsonObject::Parse(LR"({"id":"reset-confirmation","name":"Test filter"})"));
                const auto tab = L"reset-confirmation";
                const auto deletes = [&] {
                    return std::count_if(previewRequests.begin(), previewRequests.end(), [](auto const &bytes) {
                        return JsonObject::Parse(winrt::to_hstring(bytes)).GetNamedString(L"op") == L"filtersDelete";
                    });
                };
                const auto before = deletes();
                (void)ConfirmDeleteTab(tab);
                winrt::check_hresult(g_panel.deletionDialog && g_deleteConfirmationOpen ? S_OK : E_FAIL);
                const auto previous = g_panel.deletionDialog;
                co_await AwaitNativeLoaded(previous);
                bool previousClosed = false;
                auto previousToken = previous.Closed(winrt::auto_revoke, [&](auto const &, auto const &) { previousClosed = true; });
                ApplyResponse(R"({"op":"historyReset","data":{}})");
                const bool retired = !g_panel.deletionDialog && !g_deleteConfirmationOpen;
                if (!retired) previous.Hide();
                for (int frame = 0; frame < 90 && (!previousClosed || g_deleteConfirmationOpen); ++frame) co_await NextNativeFrame();
                previousToken.revoke();
                std::fprintf(stderr, "WinUI dataset reset confirmation: retired=%d deletes=%zu\n", retired,
                    static_cast<std::size_t>(deletes() - before));
                winrt::check_hresult(retired && previousClosed && deletes() == before ? S_OK : E_FAIL);

                currentStage = 137;
                const auto primaryButton = [&](auto const &self, DependencyObject const &element) -> Button {
                    if (const auto button = element.try_as<Button>(); button && button.Name() == L"PrimaryButton") return button;
                    for (int index = 0; index < Media::VisualTreeHelper::GetChildrenCount(element); ++index)
                        if (const auto button = self(self, Media::VisualTreeHelper::GetChild(element, index))) return button;
                    return nullptr;
                };
                (void)ConfirmDeleteTab(tab);
                const auto closing = g_panel.deletionDialog;
                co_await AwaitNativeLoaded(closing);
                bool resetAtClose = false;
                auto closed = closing.Closed(winrt::auto_revoke, [&](auto const &, auto const &args) {
                    if (args.Result() == ContentDialogResult::Primary) {
                        resetAtClose = true;
                        ApplyResponse(R"({"op":"historyReset","data":{}})");
                    }
                });
                const auto primary = primaryButton(primaryButton, closing);
                winrt::check_hresult(primary ? S_OK : E_FAIL);
                invoke(primary);
                for (int frame = 0; frame < 90 && (!resetAtClose || g_deleteConfirmationOpen); ++frame) co_await NextNativeFrame();
                closed.revoke();
                winrt::check_hresult(resetAtClose && !g_panel.deletionDialog &&
                    !g_deleteConfirmationOpen && deletes() == before ? S_OK : E_FAIL);

                currentStage = 138;
                (void)ConfirmDeleteTab(tab);
                const auto current = g_panel.deletionDialog;
                (void)ConfirmDeleteTab(tab);
                winrt::check_hresult(current && g_panel.deletionDialog == current ? S_OK : E_FAIL);
                co_await AwaitNativeLoaded(current);
                invoke(primaryButton(primaryButton, current));
                for (int frame = 0; frame < 90 && g_deleteConfirmationOpen; ++frame) co_await NextNativeFrame();
                winrt::check_hresult(!g_deleteConfirmationOpen && deletes() == before + 1 && g_tabDeleteRequest &&
                    requestAt(previewRequests.size() - 1).GetNamedString(L"tabId") == tab ? S_OK : E_FAIL);
                JsonObject deleted;
                deleted.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(g_tabDeleteRequest)));
                deleted.Insert(L"op", JsonValue::CreateStringValue(L"filtersDelete"));
                ApplyResponse(winrt::to_string(deleted.Stringify()));
                g_customFilters = savedFilters;
            }
            currentStage = 139;
            {
                using namespace vpaste::winui;
                for (auto const &origin : std::array<FrameworkElement, 4>{g_panel.settings,
                         g_panel.searchButton, g_panel.rows.front().favoriteButton,
                         g_panel.rows.front().favoriteButton.Content().as<FrameworkElement>()}) {
                    const auto before = previewRequests.size();
                    MainKeyInput input{.key=VK_ESCAPE};
                    input.area = MainInputArea(origin); input.blocked = NativeControlOwnsKeys(origin);
                    winrt::check_hresult(input.area == InputArea::Other && HandleMainKey(input) &&
                        previewRequests.size() == before + 1 &&
                        requestAt(before).GetNamedString(L"op") == L"dismiss" ? S_OK : E_FAIL);
                }
                const auto before = previewRequests.size();
                winrt::check_hresult(HandleMainKey({.key=VK_ESCAPE, .repeated=true, .area=InputArea::Other}) ? S_OK : E_FAIL);
                for (auto key : {VK_SPACE, VK_RETURN})
                    winrt::check_hresult(!HandleMainKey({.key=static_cast<std::uint32_t>(key), .area=InputArea::Other}) ? S_OK : E_FAIL);
                for (auto input : {MainKeyInput{.key=VK_ESCAPE, .control=true, .area=InputArea::Other},
                         MainKeyInput{.key=VK_ESCAPE, .shift=true, .area=InputArea::Other},
                         MainKeyInput{.key=VK_ESCAPE, .alt=true, .area=InputArea::Other},
                         MainKeyInput{.key=VK_ESCAPE, .meta=true, .area=InputArea::Other},
                         MainKeyInput{.key=VK_ESCAPE, .composing=true, .area=InputArea::Other},
                         MainKeyInput{.key=VK_ESCAPE, .blocked=true, .area=InputArea::Other}})
                    winrt::check_hresult(!HandleMainKey(input) ? S_OK : E_FAIL);
                winrt::check_hresult(previewRequests.size() == before ? S_OK : E_FAIL);
            }
            currentStage = 140;
            bool searchEscapeParity = true;
            {
                using namespace vpaste::winui;
                for (const auto area : {InputArea::History, InputArea::Other}) {
                    g_panel.search.Visibility(Visibility::Visible); SetSearchText(L"lookup");
                    g_searchTimer.Stop();
                    const auto before = previewRequests.size();
                    // PreviewKeyDown supplies the synchronized query state.
                    for (auto input : {MainKeyInput{.key=VK_ESCAPE, .control=true},
                             MainKeyInput{.key=VK_ESCAPE, .shift=true}, MainKeyInput{.key=VK_ESCAPE, .alt=true},
                             MainKeyInput{.key=VK_ESCAPE, .meta=true}, MainKeyInput{.key=VK_ESCAPE, .blocked=true},
                             MainKeyInput{.key=VK_ESCAPE, .composing=true}}) {
                        input.area = area; input.searchHasText = true;
                        winrt::check_hresult(!HandleMainKey(input) && SearchText() == L"lookup" &&
                            g_panel.search.Visibility() == Visibility::Visible && previewRequests.size() == before ? S_OK : E_FAIL);
                    }
                    searchEscapeParity = HandleMainKey({.key=VK_ESCAPE, .area=area, .searchHasText=true}) &&
                        SearchText().empty() && g_panel.search.Visibility() == Visibility::Visible &&
                        previewRequests.size() == before && searchEscapeParity;
                    // Keep the second assertion independent if the old handler
                    // did not clear search in the first assertion.
                    SetSearchText(L""); g_searchTimer.Stop();
                    searchEscapeParity = HandleMainKey({.key=VK_ESCAPE, .area=area}) &&
                        g_panel.search.Visibility() == Visibility::Collapsed &&
                        previewRequests.size() == before && searchEscapeParity;
                }
                g_panel.search.Visibility(Visibility::Collapsed);
                std::fprintf(stderr, "WinUI search Escape priority: correct=%d\n", searchEscapeParity);
            }
            currentStage = 141;
            bool recordResetSafe = false;
            {
                const auto countAssignments = [&] {
                    return std::count_if(previewRequests.begin(), previewRequests.end(), [](auto const &bytes) {
                        return winrt::Windows::Data::Json::JsonObject::Parse(winrt::to_hstring(bytes)).GetNamedString(L"op") == L"recordTagAssign";
                    });
                };
                const auto assignments = countAssignments();
                g_panel.recordTagEditor->Show(g_panel.addTag, 0, L"Old tag", L"old-dataset",
                    g_panel.root.RequestedTheme(), g_panel.root, EditorFocusReturn(L"", L"old-dataset"));
                co_await AwaitNativeLoaded(g_panel.recordTagEditor->TestRoot());
                g_panel.recordTagEditor->TestSave();
                auto response = winrt::Windows::Data::Json::JsonObject::Parse(
                    LR"({"op":"recordTagCreate","data":{"tag":{"id":99,"name":"Old tag"}}})");
                response.Insert(L"id", requestAt(previewRequests.size() - 1).GetNamedValue(L"id"));
                const auto focusGeneration = g_editorGeneration;
                ApplyResponse(R"({"op":"historyReset","data":{}})");
                const bool retired = !g_panel.recordTagEditor->IsOpen() && g_editorGeneration > focusGeneration;
                ApplyResponse(winrt::to_string(response.Stringify()));
                recordResetSafe = retired && countAssignments() == assignments;
                std::fprintf(stderr, "WinUI reset tag editor: retired=%d noStaleAssignment=%d\n",
                    retired, countAssignments() == assignments);
                const auto assignmentsAfterReset = countAssignments();
                g_panel.recordTagEditor->Hide(); co_await NextNativeFrame();
                g_panel.recordTagEditor->Show(g_panel.addTag, 9, L"Fresh tag", L"",
                    g_panel.root.RequestedTheme(), g_panel.root);
                co_await AwaitNativeLoaded(g_panel.recordTagEditor->TestRoot());
                g_panel.recordTagEditor->TestSave();
                const auto fresh = requestAt(previewRequests.size() - 1);
                ApplyResponse(winrt::to_string(response.Stringify()));
                winrt::check_hresult(g_panel.recordTagEditor->IsOpen() &&
                    g_panel.recordTagEditor->TestName() == L"Fresh tag" && countAssignments() == assignmentsAfterReset ? S_OK : E_FAIL);
                response.Insert(L"id", fresh.GetNamedValue(L"id"));
                response.Insert(L"op", winrt::Windows::Data::Json::JsonValue::CreateStringValue(L"recordTagRename"));
                response.Insert(L"data", winrt::Windows::Data::Json::JsonObject::Parse(LR"({"tag":{"id":9,"name":"Fresh tag"}})"));
                ApplyResponse(winrt::to_string(response.Stringify()));
                winrt::check_hresult(!g_panel.recordTagEditor->IsOpen() ? S_OK : E_FAIL);
                co_await NextNativeFrame();
            }
            currentStage = 142;
            bool filterResetSafe = false;
            {
                using namespace winrt::Windows::Data::Json;
                g_panel.filterEditor->Show(g_panel.addTag,
                    JsonObject::Parse(LR"({"id":"old-filter","name":"Old filter","filter":{}})"),
                    g_panel.root.RequestedTheme(), g_panel.root, EditorFocusReturn(L"old-filter"));
                co_await AwaitNativeLoaded(g_panel.filterEditor->TestRoot());
                g_panel.filterEditor->TestSave();
                auto response = JsonObject::Parse(LR"({"op":"filtersSave","data":{"items":[{"id":"old-filter","name":"Old filter"}]}})");
                response.Insert(L"id", requestAt(previewRequests.size() - 1).GetNamedValue(L"id"));
                const auto focusGeneration = g_editorGeneration;
                ApplyResponse(R"({"op":"historyReset","data":{}})");
                const bool retired = !g_panel.filterEditor->IsOpen() && g_editorGeneration > focusGeneration;
                ApplyFilters(JsonArray::Parse(LR"([{"id":"replacement-filter","name":"Replacement","filter":{}}])"));
                ApplyResponse(winrt::to_string(response.Stringify()));
                filterResetSafe = retired && g_customFilters.size() == 1 &&
                    g_customFilters.front().GetNamedString(L"id") == L"replacement-filter";
                std::fprintf(stderr, "WinUI reset filter editor: retired=%d replacementKept=%d\n", retired, filterResetSafe);
                g_panel.filterEditor->Hide(); co_await NextNativeFrame();
                g_panel.filterEditor->Show(g_panel.addTag,
                    JsonObject::Parse(LR"({"id":"fresh-filter","name":"Fresh filter","filter":{}})"),
                    g_panel.root.RequestedTheme(), g_panel.root);
                co_await AwaitNativeLoaded(g_panel.filterEditor->TestRoot());
                g_panel.filterEditor->TestSave();
                const auto fresh = requestAt(previewRequests.size() - 1);
                ApplyResponse(winrt::to_string(response.Stringify()));
                winrt::check_hresult(g_panel.filterEditor->IsOpen() &&
                    g_panel.filterEditor->TestName() == L"Fresh filter" ? S_OK : E_FAIL);
                response.Insert(L"id", fresh.GetNamedValue(L"id"));
                response.Insert(L"data", JsonObject::Parse(LR"({"items":[{"id":"fresh-filter","name":"Fresh filter","filter":{}}]})"));
                ApplyResponse(winrt::to_string(response.Stringify()));
                winrt::check_hresult(!g_panel.filterEditor->IsOpen() && g_customFilters.size() == 1 &&
                    g_customFilters.front().GetNamedString(L"id") == L"fresh-filter" ? S_OK : E_FAIL);
                co_await NextNativeFrame();
            }
            currentStage = 143;
            winrt::check_hresult(searchEscapeParity && recordResetSafe && filterResetSafe ? S_OK : E_FAIL);
            currentStage = 144;
            bool exportResetSafe = true;
            {
                using namespace winrt::Windows::Data::Json;
                auto &exporter = *g_panel.imageExport;
                struct RestoreChooser {
                    vpaste::winui::ImageExport &exporter;
                    ~RestoreChooser() { exporter.Cancel(); exporter.SetTestChooser({}); }
                } restoreChooser{exporter};
                const auto count = [&](const wchar_t *operation) {
                    return std::count_if(previewRequests.begin(), previewRequests.end(), [&](auto const &bytes) {
                        return JsonObject::Parse(winrt::to_hstring(bytes)).GetNamedString(L"op") == operation;
                    });
                };
                const auto prepared = [&](JsonObject const &request) {
                    auto response = JsonObject::Parse(LR"({"op":"exportPrepare","data":{"fileName":"fixture.png"}})");
                    response.Insert(L"id", request.GetNamedValue(L"id")); return response;
                };
                unsigned chooserCalls = 0;
                exporter.SetTestChooser([&](auto const &) -> std::optional<std::wstring> { ++chooserCalls; return std::nullopt; });
                exporter.Start(L"old-image"); const auto old = prepared(requestAt(previewRequests.size() - 1));
                ApplyResponse(R"({"op":"historyReset","data":{}})");
                const bool retired = !exporter.Active();
                ApplyResponse(winrt::to_string(old.Stringify()));
                exportResetSafe = retired && chooserCalls == 0;
                std::fprintf(stderr, "WinUI reset export preparation: retired=%d chooserCalls=%u\n", retired, chooserCalls);
                exporter.Cancel();
                const auto writes = count(L"exportImage"), begins = count(L"modalBegin"), ends = count(L"modalEnd");
                exporter.SetTestChooser([&](auto const &) -> std::optional<std::wstring> {
                    ApplyResponse(R"({"op":"historyReset","data":{}})"); return L"C:\\fixture-must-not-write.png";
                });
                exporter.Start(L"reset-in-chooser");
                ApplyResponse(winrt::to_string(prepared(requestAt(previewRequests.size() - 1)).Stringify()));
                const bool chooserResetSafe = !exporter.Active() && count(L"exportImage") == writes;
                exportResetSafe = chooserResetSafe && exportResetSafe;
                winrt::check_hresult(count(L"modalBegin") == begins + 1 && count(L"modalEnd") == ends + 1 ? S_OK : E_FAIL);
                std::fprintf(stderr, "WinUI reset export chooser: noStaleWrite=%d\n", chooserResetSafe);
                exporter.Cancel();
                const auto freshWrites = count(L"exportImage");
                exporter.SetTestChooser([](auto const &) -> std::optional<std::wstring> { return L"C:\\fixture-only.png"; });
                exporter.Start(L"fresh-image"); const auto fresh = prepared(requestAt(previewRequests.size() - 1));
                const auto before = previewRequests.size();
                ApplyResponse(winrt::to_string(old.Stringify()));
                winrt::check_hresult(exporter.Active() && previewRequests.size() == before ? S_OK : E_FAIL);
                ApplyResponse(winrt::to_string(fresh.Stringify()));
                const auto write = requestAt(previewRequests.size() - 1);
                winrt::check_hresult(exporter.Active() && write.GetNamedString(L"op") == L"exportImage" &&
                    write.GetNamedString(L"hash") == L"fresh-image" && count(L"exportImage") == freshWrites + 1 ? S_OK : E_FAIL);
                auto result = JsonObject::Parse(LR"({"op":"exportImage","error":"Synthetic export failure"})");
                result.Insert(L"id", write.GetNamedValue(L"id")); ApplyResponse(winrt::to_string(result.Stringify()));
                winrt::check_hresult(!exporter.Active() ? S_OK : E_FAIL);
                exporter.Start(L"retry-image");
                ApplyResponse(winrt::to_string(prepared(requestAt(previewRequests.size() - 1)).Stringify()));
                result.Remove(L"error"); result.Insert(L"data", JsonObject{});
                result.Insert(L"id", requestAt(previewRequests.size() - 1).GetNamedValue(L"id"));
                ApplyResponse(winrt::to_string(result.Stringify()));
                winrt::check_hresult(!exporter.Active() && count(L"exportImage") == freshWrites + 2 ? S_OK : E_FAIL);
                DismissFeedback();
            }
            currentStage = 145;
            bool menusResetSafe = true;
            {
                using namespace winrt::Windows::Data::Json;
                auto response = JsonObject::Parse(LR"({"op":"query","data":{"items":[{"hash":"menu-reset","itemType":"Text"}],"hasMore":false}})");
                response.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(++g_requestId)));
                ApplyResponse(winrt::to_string(response.Stringify())); co_await NextNativeFrame();
                g_tagIds = {10}; g_tagNames = {L"Menu reset tag"}; RebuildTagFilter();
                for (const auto &origin : std::array<FrameworkElement, 3>{g_panel.rows.front().surface,
                         DynamicTab(L"record:10"), DynamicTab(L"fresh-filter")}) {
                    co_await AwaitNativeLoaded(origin);
                    const auto menu = origin == g_panel.rows.front().surface
                        ? Controls::Primitives::FlyoutBase{EnsureCardContextMenu(g_panel.rows.front(), g_hashes.front())}
                        : Controls::Primitives::FlyoutBase{DynamicTabMenu(origin.as<SelectorBarItem>())};
                    menu.ShowAt(origin);
                    for (int frame = 0; frame < 30 && !menu.IsOpen(); ++frame) co_await NextNativeFrame();
                    co_await NextNativeFrame();
                    winrt::check_hresult(menu.IsOpen() ? S_OK : E_FAIL);
                    ApplyResponse(R"({"op":"historyReset","data":{}})");
                    co_await NextNativeFrame();
                    menusResetSafe = !menu.IsOpen() && menusResetSafe;
                    std::fprintf(stderr, "WinUI reset context menu: origin=%ls closed=%d\n",
                        winrt::get_class_name(origin).c_str(), !menu.IsOpen());
                    co_await CloseNativeFlyout(menu);
                }
                // Replacement data still owns a functional native card menu.
                response.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(g_latestHistoryRequestId)));
                ApplyResponse(winrt::to_string(response.Stringify())); co_await NextNativeFrame();
                const auto menu = EnsureCardContextMenu(g_panel.rows.front(), g_hashes.front());
                menu.ShowAt(g_panel.rows.front().surface); co_await NextNativeFrame();
                const auto before = previewRequests.size();
                Automation::Peers::FrameworkElementAutomationPeer::CreatePeerForElement(CardShortcutGrid(menu).Children().GetAt(0).as<Button>())
                    .GetPattern(Automation::Peers::PatternInterface::Invoke).as<Automation::Provider::IInvokeProvider>().Invoke();
                co_await NextNativeFrame();
                winrt::check_hresult(previewRequests.size() == before + 1 && requestAt(before).GetNamedString(L"op") == L"paste" &&
                    requestAt(before).GetNamedString(L"hash") == L"menu-reset" ? S_OK : E_FAIL);
                co_await CloseNativeFlyout(menu);
            }
            currentStage = 146;
            bool searchShowParity = true;
            {
                const auto previous = g_behavior;
                for (const bool retain : {false, true}) {
                    g_behavior.retainSearch = retain;
                    g_panel.search.Visibility(Visibility::Visible); SetSearchText(L"reopen query");
                    SetVisible(false, true, false); SetVisible(true, true, false);
                    searchShowParity = g_panel.search.Visibility() == (retain ? Visibility::Visible : Visibility::Collapsed) &&
                        SearchText() == (retain ? L"reopen query" : L"") && searchShowParity;
                }
                SetSearchText(L""); g_panel.search.Visibility(Visibility::Collapsed);
                SetVisible(false, true, false); SetVisible(true, true, false);
                winrt::check_hresult(g_panel.search.Visibility() == Visibility::Collapsed ? S_OK : E_FAIL);
                g_behavior.retainSearch = false;
                SetVisible(false, true, false);
                g_panel.search.Visibility(Visibility::Visible); SetSearchText(L"same editing session");
                SetVisible(true, false, false);
                winrt::check_hresult(g_panel.search.Visibility() == Visibility::Visible &&
                    SearchText() == L"same editing session" ? S_OK : E_FAIL);
                g_behavior = previous; SetSearchText(L""); g_searchTimer.Stop();
                g_panel.search.Visibility(Visibility::Collapsed);
                std::fprintf(stderr, "WinUI fresh-show search retention: correct=%d\n", searchShowParity);
            }
            currentStage = 147;
            winrt::check_hresult(exportResetSafe && menusResetSafe && searchShowParity ? S_OK : E_FAIL);
            currentStage = 148;
            bool deferredSearchSafe = true;
            {
                using namespace winrt::Windows::Data::Json;
                const auto pastes = [&] {
                    return std::count_if(previewRequests.begin(), previewRequests.end(), [](auto const &bytes) {
                        const auto op = JsonObject::Parse(winrt::to_hstring(bytes)).GetNamedString(L"op");
                        return op == L"paste" || op == L"pastePlain" || op == L"quickPaste";
                    });
                };
                const auto submit = [&](bool plain = false, bool quick = false) {
                    g_panel.search.Visibility(Visibility::Visible); SetSearchText(L"deferred query");
                    g_searchTimer.Stop(); RequestHistory(); SubmitSearch(plain, 0, quick);
                    winrt::check_hresult(g_searchSubmitRequestId == g_latestQueryId && g_searchSubmitRequestId ? S_OK : E_FAIL);
                    return g_latestQueryId;
                };
                const auto result = [&](std::uint64_t id) {
                    auto response = JsonObject::Parse(LR"({"op":"query","data":{"items":[{"hash":"deferred-result","itemType":"Text"}],"hasMore":false}})");
                    response.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(id)));
                    ApplyResponse(winrt::to_string(response.Stringify()));
                };
                ApplyResponse(R"({"op":"updateStateChanged","data":{"revision":1000000,"status":"ready","portable":false,"source":"direct","availableVersion":"99.0.0-test"}})");
                co_await NextNativeFrame();
                for (int overlay = 0; overlay < 3; ++overlay) {
                    const auto before = pastes();
                    const auto pending = submit(overlay == 1, overlay == 2);
                    if (overlay == 0) {
                        ShowFilterEditor(JsonObject{});
                        co_await AwaitNativeLoaded(g_panel.filterEditor->TestRoot());
                    } else if (overlay == 1) {
                        (void)ConfirmDeleteTab(L"fresh-filter");
                        co_await AwaitNativeLoaded(g_panel.deletionDialog);
                    } else {
                        Automation::Peers::FrameworkElementAutomationPeer::CreatePeerForElement(g_panel.appActions->UpdateButton())
                            .GetPattern(Automation::Peers::PatternInterface::Invoke).as<Automation::Provider::IInvokeProvider>().Invoke();
                        co_await AwaitNativeLoaded(g_panel.appActions->TestDialog());
                    }
                    const bool retired = g_searchSubmitRequestId == 0;
                    if (overlay == 0) g_panel.filterEditor->Hide();
                    else if (overlay == 1) g_panel.deletionDialog.Hide();
                    else g_panel.appActions->Deactivate();
                    for (int frame = 0; frame < 90 && (NativeEditorOpen() || g_deleteConfirmationOpen); ++frame)
                        co_await NextNativeFrame();
                    winrt::check_hresult(!NativeEditorOpen() && !g_deleteConfirmationOpen ? S_OK : E_FAIL);
                    result(pending);
                    const bool noPaste = pastes() == before;
                    deferredSearchSafe = retired && noPaste && deferredSearchSafe;
                    std::fprintf(stderr, "WinUI canceled overlay search: kind=%d retired=%d noLatePaste=%d\n", overlay, retired, noPaste);
                    const auto afterCancel = pastes();
                    const auto beforeFresh = previewRequests.size();
                    const auto fresh = submit(overlay == 1, overlay == 2); result(fresh); result(fresh);
                    const auto paste = requestAfter(overlay == 1 ? L"pastePlain" : overlay == 2 ? L"quickPaste" : L"paste", beforeFresh);
                    winrt::check_hresult(pastes() == afterCancel + 1 && !g_searchSubmitRequestId &&
                        paste.GetNamedString(L"hash") == L"deferred-result" ? S_OK : E_FAIL);
                }
                for (int kind = 0; kind < 4; ++kind) {
                    const auto before = pastes();
                    const auto pending = submit();
                    const FrameworkElement origin = kind == 0 ? FrameworkElement{g_panel.rows.front().surface} :
                        kind == 1 ? FrameworkElement{DynamicTab(L"record:10")} :
                        kind == 2 ? FrameworkElement{DynamicTab(L"fresh-filter")} : FrameworkElement{g_panel.addTag};
                    co_await AwaitNativeLoaded(origin);
                    const auto menu = kind == 3 ? g_panel.addTag.Flyout()
                        : kind == 0 ? Controls::Primitives::FlyoutBase{EnsureCardContextMenu(g_panel.rows.front(), g_hashes.front())}
                        : Controls::Primitives::FlyoutBase{DynamicTabMenu(origin.as<SelectorBarItem>())};
                    menu.ShowAt(origin);
                    for (int frame = 0; frame < 30 && !menu.IsOpen(); ++frame) co_await NextNativeFrame();
                    co_await NextNativeFrame();
                    winrt::check_hresult(menu.IsOpen() ? S_OK : E_FAIL);
                    const bool retired = g_searchSubmitRequestId == 0;
                    co_await CloseNativeFlyout(menu);
                    result(pending);
                    const bool noPaste = pastes() == before;
                    deferredSearchSafe = retired && noPaste && deferredSearchSafe;
                    std::fprintf(stderr, "WinUI canceled menu search: kind=%d retired=%d noLatePaste=%d\n", kind, retired, noPaste);
                    const auto fresh = submit(); result(fresh); result(fresh);
                    winrt::check_hresult(pastes() == before + 1 && !g_searchSubmitRequestId ? S_OK : E_FAIL);
                }
                SetSearchText(L""); g_searchTimer.Stop(); g_panel.search.Visibility(Visibility::Collapsed);
            }
            currentStage = 149;
            bool hiddenMenusSafe = true;
            {
                const auto card = g_panel.rows.front().surface;
                for (const auto &origin : std::array<FrameworkElement, 4>{card, DynamicTab(L"record:10"),
                         DynamicTab(L"fresh-filter"), g_panel.addTag}) {
                    co_await AwaitNativeLoaded(origin);
                    const auto menu = origin == g_panel.addTag ? g_panel.addTag.Flyout()
                        : origin == card ? Controls::Primitives::FlyoutBase{EnsureCardContextMenu(g_panel.rows.front(), g_hashes.front())}
                        : Controls::Primitives::FlyoutBase{DynamicTabMenu(origin.as<SelectorBarItem>())};
                    menu.ShowAt(origin);
                    for (int frame = 0; frame < 30 && !menu.IsOpen(); ++frame) co_await NextNativeFrame();
                    co_await NextNativeFrame();
                    winrt::check_hresult(menu.IsOpen() ? S_OK : E_FAIL);
                    SetVisible(false, true, false); SetVisible(true, false, false);
                    co_await NextNativeFrame();
                    hiddenMenusSafe = !menu.IsOpen() && hiddenMenusSafe;
                    std::fprintf(stderr, "WinUI hidden panel menu: origin=%ls closed=%d\n",
                        winrt::get_class_name(origin).c_str(), !menu.IsOpen());
                    co_await CloseNativeFlyout(menu);
                }
            }
            currentStage = 150;
            bool hiddenDeleteSafe = false;
            {
                const auto deletes = [&] {
                    return std::count_if(previewRequests.begin(), previewRequests.end(), [](auto const &bytes) {
                        return winrt::Windows::Data::Json::JsonObject::Parse(winrt::to_hstring(bytes)).GetNamedString(L"op") == L"filtersDelete";
                    });
                };
                const auto before = deletes();
                (void)ConfirmDeleteTab(L"fresh-filter");
                const auto dialog = g_panel.deletionDialog;
                co_await AwaitNativeLoaded(dialog);
                SetVisible(false, true, false); SetVisible(true, false, false);
                const auto deadline = std::chrono::steady_clock::now() + std::chrono::seconds(3);
                while (g_deleteConfirmationOpen && std::chrono::steady_clock::now() < deadline) co_await NextNativeFrame();
                hiddenDeleteSafe = !g_deleteConfirmationOpen && !g_panel.deletionDialog;
                std::fprintf(stderr, "WinUI hidden panel confirmation: closed=%d\n", hiddenDeleteSafe);
                dialog.Hide();
                for (int frame = 0; frame < 90 && g_deleteConfirmationOpen; ++frame) co_await NextNativeFrame();
                winrt::check_hresult(!g_deleteConfirmationOpen && deletes() == before ? S_OK : E_FAIL);
                (void)ConfirmDeleteTab(L"fresh-filter");
                winrt::check_hresult(g_deleteConfirmationOpen && g_panel.deletionDialog != dialog ? S_OK : E_FAIL);
                co_await AwaitNativeLoaded(g_panel.deletionDialog);
                g_panel.deletionDialog.Hide();
                for (int frame = 0; frame < 90 && g_deleteConfirmationOpen; ++frame) co_await NextNativeFrame();
                winrt::check_hresult(!g_deleteConfirmationOpen && deletes() == before ? S_OK : E_FAIL);
            }
            currentStage = 151;
            winrt::check_hresult(deferredSearchSafe && hiddenMenusSafe && hiddenDeleteSafe ? S_OK : E_FAIL);
            currentStage = 152;
            SetSearchText(L""); if (g_searchTimer) g_searchTimer.Stop();
            SelectBuiltinCategory(0, false); g_historyView.resetOnShow = false;
            const auto steady = winrt::Windows::Data::Json::JsonObject::Parse(
                LR"({"op":"query","data":{"items":[{"hash":"steady-surface","itemType":"Text","previewText":"Keep my realized card"}],"hasMore":false}})");
            const auto refreshSteady = [&] {
                RequestHistory();
                steady.Insert(L"id", winrt::Windows::Data::Json::JsonValue::CreateNumberValue(static_cast<double>(g_latestQueryId)));
                ApplyResponse(winrt::to_string(steady.Stringify()));
            };
            refreshSteady(); co_await NextNativeFrame(); co_await NextNativeFrame();
            const auto steadyCard = g_panel.history.Items().GetAt(0);
            g_panel.rows.front().time.Text(L"Stale relative time");
            g_panel.history.SelectedIndex(-1); g_selectedHash.clear();
            g_panel.rows.front().outline.Visibility(Visibility::Collapsed);
            g_historyView.resetOnShow = true;
            steady.GetNamedObject(L"data").Insert(L"hasMore", winrt::Windows::Data::Json::JsonValue::CreateBooleanValue(true));
            steady.GetNamedObject(L"data").Insert(L"nextId", winrt::Windows::Data::Json::JsonValue::CreateNumberValue(12));
            refreshSteady();
            winrt::check_hresult(g_panel.history.Items().GetAt(0) == steadyCard &&
                g_panel.rows.front().time.Text() != L"Stale relative time" &&
                g_hasMore && g_nextId == 12 && g_panel.more.IsEnabled() &&
                g_panel.history.SelectedIndex() == 0 && g_selectedHash == L"steady-surface" &&
                (vpaste::winui::HighContrastEnabled() || g_panel.rows.front().outline.Visibility() == Visibility::Visible) ? S_OK : E_FAIL);
            co_await NextNativeFrame();
            currentStage = 153;
            winrt::check_hresult(g_panel.history.ItemContainerTransitions().Size() == 0 &&
                g_panel.loading.Visibility() == Visibility::Collapsed && g_panel.history.Opacity() == 1 ? S_OK : E_FAIL);
            const auto frame = steadyCard.as<FrameworkElement>();
            winrt::check_hresult(vpaste::winui::AnimateResultItem(frame, 13, true) ? S_OK : E_FAIL);
            const auto animation = frame.Resources().Lookup(winrt::box_value(L"VPaste.ResultAnimation"))
                .as<winrt::Microsoft::UI::Composition::Vector3KeyFrameAnimation>();
            winrt::check_hresult(animation.DelayTime() == std::chrono::milliseconds(18) &&
                animation.Duration() == std::chrono::milliseconds(320) ? S_OK : E_FAIL);
            winrt::check_hresult(!vpaste::winui::AnimateResultItem(frame, 13, false) &&
                frame.Translation().x == 0 && !frame.Resources().HasKey(winrt::box_value(L"VPaste.ResultAnimation")) ? S_OK : E_FAIL);
            completion->set_value({S_OK, currentStage});
        } catch (...) {
            completion->set_value({winrt::to_hresult(), currentStage});
        }
}

winrt::Windows::Foundation::IAsyncAction BenchmarkCategorySwitches() {
    using namespace winrt::Windows::Data::Json;
    JsonArray all, subset;
    for (int index = 0; index < 36; ++index) {
        JsonObject item; item.Insert(L"hash", JsonValue::CreateStringValue(L"category-benchmark-" + std::to_wstring(index)));
        item.Insert(L"previewText", JsonValue::CreateStringValue(L"Category benchmark clipboard text"));
        item.Insert(L"itemType", JsonValue::CreateStringValue(L"Text")); all.Append(item);
        if (index % 3 == 0) subset.Append(item);
    }
    const auto response = [&](JsonArray items) {
        JsonObject data; data.Insert(L"items", items);
        JsonObject result; result.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(g_latestHistoryRequestId)));
        result.Insert(L"op", JsonValue::CreateStringValue(L"query")); result.Insert(L"data", data);
        return winrt::to_string(result.Stringify());
    };
    using Clock = std::chrono::steady_clock;
    const auto ms = [](auto start) { return std::chrono::duration<double, std::milli>(Clock::now() - start).count(); };
    SelectBuiltinCategory(0); ApplyResponse(response(all)); co_await NextNativeFrame();
    for (int cycle = 0; cycle < 6; ++cycle) {
        const auto selected = cycle % 2 == 0 ? 1 : 0;
        const auto start = Clock::now(); SelectBuiltinCategory(selected);
        const auto dispatch = ms(start);
        co_await NextNativeFrame(); const auto feedback = ms(start);
        const auto firstFrame = g_panel.rows.front().frame;
        const auto apply = Clock::now(); ApplyResponse(response(selected ? subset : all));
        const auto build = ms(apply);
        winrt::check_hresult(g_panel.rows.front().frame == firstFrame &&
            g_panel.rows.size() == (selected ? 12 : 36) ? S_OK : E_FAIL);
        for (std::size_t index = 0; index < g_panel.rows.size(); ++index)
            winrt::check_hresult(g_panel.rows[index].shortcutHint.Child().as<winrt::Microsoft::UI::Xaml::Controls::TextBlock>().Text() ==
                L"Alt+" + std::to_wstring(index + 1) ? S_OK : E_FAIL);
        co_await NextNativeFrame();
        std::fprintf(stderr, "WinUI category benchmark: cycle=%d dispatchMs=%.2f feedbackFrameMs=%.2f applyMs=%.2f resultFrameMs=%.2f\n",
            cycle, dispatch, feedback, build, ms(apply));
    }
}

// Loaded-control checks also run on an isolated desktop that does not deliver
// compositor frames. Keep the full animation/focus suite on its existing path.
winrt::Windows::Foundation::IAsyncAction CheckDesktopFollowup(std::uint32_t &stage) {
    using namespace winrt::Microsoft::UI::Xaml;
    using namespace winrt::Microsoft::UI::Xaml::Controls;
    using namespace winrt::Windows::Data::Json;
    co_await AwaitNativeLoaded(g_panel.root);
    const auto bounds = [](FrameworkElement child, UIElement parent) {
        return child.TransformToVisual(parent).TransformBounds(
            {0, 0, static_cast<float>(child.ActualWidth()), static_cast<float>(child.ActualHeight())});
    };
    const auto withinDip = [](double actual, double expected) { return std::abs(actual - expected) <= 1.0; };
    const auto layout = [] {
        const auto width = static_cast<float>(g_panel.root.Width());
        const auto height = static_cast<float>(g_panel.root.Height());
        g_panel.root.Measure({width, height});
        g_panel.root.Arrange({0, 0, width, height});
        g_panel.root.UpdateLayout();
    };
    stage = 261;
    ApplyBehavior(R"({"quickInput":true})");
    layout();
    for (std::uint32_t index = 0; index < 2; ++index) {
        const auto tab = g_panel.filter.Items().GetAt(index);
        co_await AwaitNativeLoaded(tab);
        PrepareTabTemplate(tab);
        const auto pad = tab.Padding();
        winrt::check_hresult(withinDip(tab.MinWidth(), 58) &&
            withinDip(pad.Left, 10) && withinDip(pad.Right, 10) ? S_OK : E_FAIL);
    }
    const auto expectedHintStyle = Application::Current().Resources()
        .Lookup(winrt::box_value(L"VPaste.CategoryShortcutHintText")).as<Style>();
    const auto indicatorColor = g_panel.tabIndicatorHost.BorderBrush().as<Media::SolidColorBrush>().Color();
    for (bool english : {false, true}) {
        WindowProc(g_panel.window, kSetLanguage, english, 0);
        ShowAltHints(false); layout();
        const auto firstWidth = g_panel.filter.Items().GetAt(0).ActualWidth();
        const auto secondWidth = g_panel.filter.Items().GetAt(1).ActualWidth();
        std::array<winrt::Windows::Foundation::Rect, 2> textBefore{};
        std::array<winrt::Windows::Foundation::Rect, 2> iconBefore{};
        std::array<double, 2> tabHeightBefore{};
        for (std::uint32_t index = 0; index < 2; ++index) {
            const auto tab = g_panel.filter.Items().GetAt(index);
            const auto templateRoot = Media::VisualTreeHelper::GetChild(tab, 0).as<Grid>();
            const auto icon = templateRoot.FindName(L"PART_IconVisual").as<FrameworkElement>();
            const auto labelText = templateRoot.FindName(L"PART_TextVisual").as<TextBlock>();
            textBefore[index] = bounds(labelText, tab);
            iconBefore[index] = bounds(icon, tab);
            tabHeightBefore[index] = tab.ActualHeight();
            winrt::check_hresult(std::abs(icon.Opacity() - 1.0) <= 0.01 ? S_OK : E_FAIL);
        }
        g_panel.filter.SelectedItem(g_panel.filter.Items().GetAt(0));
        VisualStateManager::GoToState(g_panel.filter.Items().GetAt(0), L"SelectedNormal", false);
        ShowAltHints(true); layout(); g_panel.root.UpdateLayout();
        for (std::uint32_t index = 0; index < 2; ++index) {
            const auto tab = g_panel.filter.Items().GetAt(index);
            const auto templateRoot = Media::VisualTreeHelper::GetChild(tab, 0).as<Grid>();
            const auto iconElement = templateRoot.FindName(L"PART_IconVisual").as<FrameworkElement>();
            const auto iconRect = bounds(iconElement, tab);
            const auto labelText = templateRoot.FindName(L"PART_TextVisual").as<TextBlock>();
            const auto label = bounds(labelText, tab);
            bool found = false;
            for (auto const &child : templateRoot.Children()) {
                if (Automation::AutomationProperties::GetAutomationId(child) != L"category-shortcut-hint") continue;
                const auto hint = child.as<Border>();
                const auto hintText = hint.Child().as<TextBlock>();
                const auto badge = bounds(hint, tab);
                const auto hintColor = hintText.Foreground().as<Media::SolidColorBrush>().Color();
                const auto labelColor = labelText.Foreground().as<Media::SolidColorBrush>().Color();
                const double beforeCenterY = textBefore[index].Y + textBefore[index].Height / 2.0;
                const double afterCenterY = label.Y + label.Height / 2.0;
                std::fprintf(stderr,
                    "WinUI Alt badge(M1): en=%d tab=%u tabH=%.1f->%.1f textY=%.1f->%.1f textH=%.1f->%.1f centerY=%.1f->%.1f (mid=%.1f) iconY=%.1f->%.1f badge=(%.1f,%.1f %.1fx%.1f) rows=%u cols=%u weight=%u\n",
                    english, index, tabHeightBefore[index], tab.ActualHeight(),
                    textBefore[index].Y, label.Y, textBefore[index].Height, label.Height,
                    beforeCenterY, afterCenterY, tab.ActualHeight() / 2.0,
                    iconBefore[index].Y, iconRect.Y,
                    badge.X, badge.Y, badge.Width, badge.Height,
                    templateRoot.RowDefinitions().Size(), templateRoot.ColumnDefinitions().Size(),
                    hintText.FontWeight().Weight);
                const bool neutralColor = hintText.Style() == expectedHintStyle &&
                    hintColor != indicatorColor &&
                    (index != 0 || hintColor != labelColor);
                const bool textStable = std::abs(label.Y - textBefore[index].Y) <= 0.5 &&
                    std::abs(afterCenterY - beforeCenterY) <= 0.5 &&
                    std::abs(label.Height - textBefore[index].Height) <= 0.5 &&
                    std::abs(afterCenterY - tab.ActualHeight() / 2.0) <= 1.5 &&
                    std::abs(tab.ActualHeight() - kHeaderHeight) <= 0.5;
                winrt::check_hresult(hint.Visibility() == Visibility::Visible && !hint.IsHitTestVisible() &&
                    std::abs(iconElement.Opacity()) <= 0.01 &&
                    withinDip(tab.ActualWidth(), index == 0 ? firstWidth : secondWidth) &&
                    withinDip(badge.Width, 16) && withinDip(badge.Height, 16) &&
                    std::abs((badge.X + badge.Width / 2.0) - (iconRect.X + iconRect.Width / 2.0)) <= 0.5 &&
                    std::abs((badge.Y + badge.Height / 2.0) - (iconRect.Y + iconRect.Height / 2.0)) <= 0.5 &&
                    badge.X + badge.Width <= label.X + 1.0 &&
                    hintText.FontWeight().Weight == 400 &&
                    neutralColor && textStable ? S_OK : E_FAIL);
                found = true;
                break;
            }
            winrt::check_hresult(found ? S_OK : E_FAIL);
        }
        ShowAltHints(false); layout();
        for (std::uint32_t index = 0; index < 2; ++index) {
            const auto tab = g_panel.filter.Items().GetAt(index);
            const auto templateRoot = Media::VisualTreeHelper::GetChild(tab, 0).as<Grid>();
            const auto icon = templateRoot.FindName(L"PART_IconVisual").as<FrameworkElement>();
            winrt::check_hresult(std::abs(icon.Opacity() - 1.0) <= 0.01 ? S_OK : E_FAIL);
        }
    }
    {
        // 验证方案 1b：无自定义标签隐藏竖线、有自定义标签显示 1×16 竖线、固定区置顶且下划线同步与裁剪准确。
        const auto savedFilters = g_customFilters;
        const auto savedTagIds = g_tagIds;
        const auto savedTagNames = g_tagNames;
        ApplyFilters(winrt::Windows::Data::Json::JsonArray{});
        g_tagIds.clear(); g_tagNames.clear(); RebuildDynamicTabs(); layout();
        winrt::check_hresult(g_panel.tabDivider.Visibility() == Visibility::Collapsed ? S_OK : E_FAIL);
        winrt::Windows::Data::Json::JsonArray many;
        for (int i = 0; i < 8; ++i) {
            winrt::Windows::Data::Json::JsonObject item;
            item.Insert(L"id", winrt::Windows::Data::Json::JsonValue::CreateStringValue(L"pin-test-" + std::to_wstring(i)));
            item.Insert(L"name", winrt::Windows::Data::Json::JsonValue::CreateStringValue(L"Category " + std::to_wstring(i)));
            item.Insert(L"filter", winrt::Windows::Data::Json::JsonObject{});
            many.Append(item);
        }
        ApplyFilters(many); layout();
        co_await NextNativeFrame(); layout();
        winrt::check_hresult(g_panel.tabDivider.Visibility() == Visibility::Visible &&
            withinDip(g_panel.tabDivider.ActualWidth(), 1) &&
            withinDip(g_panel.tabDivider.ActualHeight(), 16) ? S_OK : E_FAIL);
        g_panel.customTabs.SelectedItem(nullptr);
        g_panel.filter.SelectedItem(g_panel.filter.Items().GetAt(0));
        SyncTabIndicator();
        const auto fixedBefore = bounds(g_panel.filter.Items().GetAt(0), g_panel.tabArea);
        const auto indicatorBefore = g_panel.tabIndicator->Target();
        if (g_panel.filterScroll.ScrollableWidth() > 20) {
            g_panel.filterScroll.ChangeView(winrt::box_value(24.0).as<winrt::Windows::Foundation::IReference<double>>(), nullptr, nullptr, true);
            co_await NextNativeFrame(); layout();
            const auto fixedAfter = bounds(g_panel.filter.Items().GetAt(0), g_panel.tabArea);
            const auto indicatorAfter = g_panel.tabIndicator->Target();
            winrt::check_hresult(withinDip(fixedBefore.X, fixedAfter.X) &&
                withinDip(indicatorBefore.X, indicatorAfter.X) &&
                withinDip(indicatorBefore.Width, indicatorAfter.Width) ? S_OK : E_FAIL);
            // 选中自定义标签并滚动时，下划线裁剪区左缘必须锁定在 filterScrollHost 左缘，防止窜入固定区。
            g_panel.filter.SelectedItem(nullptr);
            g_panel.customTabs.SelectedItem(g_panel.customTabs.Items().GetAt(0));
            g_panel.indicatorCrossingToScroll = false;
            SyncTabIndicator();
            co_await NextNativeFrame();
            const auto scrollHostBounds = bounds(g_panel.filterScrollHost, g_panel.tabIndicatorHost);
            const auto clip = g_panel.tabIndicatorHost.Clip().try_as<Media::RectangleGeometry>();
            winrt::check_hresult(clip && withinDip(clip.Rect().X, scrollHostBounds.X) ? S_OK : E_FAIL);
            g_panel.filterScroll.ChangeView(winrt::box_value(0.0).as<winrt::Windows::Foundation::IReference<double>>(), nullptr, nullptr, true);
        }
        g_customFilters = savedFilters;
        g_tagIds = savedTagIds;
        g_tagNames = savedTagNames;
        g_panel.customTabs.SelectedItem(nullptr);
        g_panel.filter.SelectedItem(g_panel.filter.Items().GetAt(0));
        RebuildDynamicTabs(); layout();
    }
    stage = 262;
    layout();
    const auto queue = bounds(g_panel.queueOpen, g_panel.header);
    const auto settings = bounds(g_panel.settings, g_panel.header);
    std::fprintf(stderr, "WinUI toolbar: settings inset=%.1f gap=%.1f\n",
        g_panel.header.ActualWidth() - settings.X - settings.Width, settings.X - queue.X - queue.Width);
    winrt::check_hresult(withinDip(g_panel.header.ActualWidth() - settings.X - settings.Width, 28) &&
        withinDip(settings.X - queue.X - queue.Width, 8) ? S_OK : E_FAIL);
    for (const auto button : {g_panel.queueOpen, g_panel.settings, g_panel.appActions->ToolsButton()}) {
        if (button.Visibility() != Visibility::Visible) continue;
        const auto artwork = button == g_panel.settings ? ReadAnimatedIcon(button).as<IconElement>() : button.Content().as<IconElement>();
        const auto icon = bounds(artwork, button);
        std::fprintf(stderr, "WinUI toolbar hit target: %.1fx%.1f icon=(%.1f,%.1f) %.1fx%.1f\n",
            button.ActualWidth(), button.ActualHeight(), icon.X, icon.Y, icon.Width, icon.Height);
        winrt::check_hresult(withinDip(button.ActualWidth(), vpaste::winui::HeaderButtonWidth) &&
            withinDip(button.ActualHeight(), vpaste::winui::HeaderButtonHeight) &&
            withinDip(icon.Width, 16) && withinDip(icon.Height, 16) &&
            withinDip(icon.X + icon.Width / 2, button.ActualWidth() / 2) &&
            withinDip(icon.Y + icon.Height / 2, button.ActualHeight() / 2) ? S_OK : E_FAIL);
    }
    stage = 263;
    ShowSearch();
    const auto editor = g_panel.search;
    editor.Text(L"d"); RequestHistory();
    const auto earlier = g_latestHistoryRequestId;
    editor.Text(L"dd"); editor.Text(L"ddd"); RequestHistory();
    auto stale = JsonObject::Parse(LR"({"op":"query","data":{"items":[]}})");
    stale.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(earlier)));
    ApplyResponse(winrt::to_string(stale.Stringify()));
    winrt::check_hresult(editor.Text() == L"ddd" && SearchText() == L"ddd" ? S_OK : E_FAIL);
    editor.Text(L"");
    winrt::check_hresult(SearchText().empty() && g_searchTimer.Interval() == std::chrono::milliseconds(40) ? S_OK : E_FAIL);
    g_searchTimer.Stop();
    stage = 264;
    struct Fixture { ~Fixture() { RemoveTutorial(); } } fixture;
    const auto savedTabs = g_customFilters.size();
    ApplyResponse(R"({"op":"nativeTutorialOpen","data":{"session":2,"preview":true,"mac":false,"ready":true,"shortcut":"Alt + V","filters":[],"items":[],"error":""}})");
    ApplyResponse(R"({"op":"nativeTutorialState","data":{"session":1,"items":[{"id":"guide-test","name":"Stale"}]}})");
    winrt::check_hresult(!DynamicTab(L"guide-test") ? S_OK : E_FAIL);
    ApplyResponse(R"({"op":"nativeTutorialState","data":{"session":2,"ready":true,"filters":[],
        "items":[{"id":"guide-test","name":"Guide","emoji":"🖼️"}]}})");
    winrt::check_hresult(DynamicTab(L"guide-test") && g_customFilters.size() == savedTabs ? S_OK : E_FAIL);
    RemoveTutorial();
    winrt::check_hresult(!DynamicTab(L"guide-test") && !g_tutorialPreviewFilters ? S_OK : E_FAIL);
    stage = 265;
}

void CheckEmptySearchFocus(std::vector<std::string> const &requests, std::uint32_t &stage) {
    using namespace winrt::Microsoft::UI::Xaml;
    using namespace winrt::Windows::Data::Json;
    stage = 266;
    const auto island = winrt::Microsoft::UI::GetWindowFromWindowId(g_panel.xamlSource.SiteBridge().WindowId());
    SetFocus(island);
    ShowSearch();
    const auto editor = g_panel.search;
    const auto focused = [&] { return Input::FocusManager::GetFocusedElement(g_panel.root.XamlRoot()); };
    winrt::check_hresult(focused() == editor ? S_OK : E_FAIL);
    const auto reply = [](bool match) {
        auto result = JsonObject::Parse(match
            ? LR"({"op":"query","data":{"items":[{"hash":"search-fixture","itemType":"Text","previewText":"alpha"}]}})"
            : LR"({"op":"query","data":{"items":[]}})");
        result.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(g_latestHistoryRequestId)));
        ApplyResponse(winrt::to_string(result.Stringify()));
    };
    editor.Text(L"alpha"); RequestHistory(); reply(true);
    editor.Text(L"alphax"); editor.Select(6, 0);
    SubmitSearch(); // An Enter on zero matches must not paste the old card.
    const auto beforeEmpty = requests.size();
    reply(false);
    winrt::check_hresult(g_hashes.empty() && g_panel.emptyState.Visibility() == Visibility::Visible &&
        g_searchSubmitRequestId == 0 && requests.size() == beforeEmpty + 1 &&
        JsonObject::Parse(winrt::to_hstring(requests.back())).GetNamedString(L"op") == L"previewDismiss" ? S_OK : E_FAIL);
    stage = 267;
    // Replay the Rust preview-close response at its real native focus endpoint.
    WindowProc(g_panel.window, kFocusHistory, 0, 0);
    winrt::check_hresult(focused() == editor && editor.Text() == L"alphax" && editor.SelectionStart() == 6 ? S_OK : E_FAIL);
    editor.Select(5, 1); editor.SelectedText(L"");
    RequestHistory(); reply(true);
    winrt::check_hresult(focused() == editor && SearchText() == L"alpha" && g_hashes.size() == 1 ? S_OK : E_FAIL);
    WindowProc(g_panel.window, kFocusHistory, 1, 0); // Explicit keyboard handoff still works.
    winrt::check_hresult(MainInputArea(focused()) == vpaste::winui::InputArea::History ? S_OK : E_FAIL);
    stage = 268;
}

winrt::Windows::Foundation::IAsyncAction CheckCardHoverScroll(std::uint32_t &stage) {
    using namespace winrt::Microsoft::UI::Xaml;
    using namespace winrt::Microsoft::UI::Xaml::Controls;
    using namespace winrt::Windows::Data::Json;
    stage = 258;
    RequestHistory();
    JsonArray items;
    for (const auto *hash : {L"scroll-a", L"scroll-b"}) {
        JsonObject item;
        std::wstring text;
        for (int line = 1; line <= 16; ++line) {
            text += std::wstring{hash} + L" text line " + std::to_wstring(line) + L"\n";
        }
        item.Insert(L"hash", JsonValue::CreateStringValue(hash));
        item.Insert(L"itemType", JsonValue::CreateStringValue(L"Text"));
        item.Insert(L"previewText", JsonValue::CreateStringValue(text));
        items.Append(item);
    }
    JsonObject data; data.Insert(L"items", items);
    JsonObject response; response.Insert(L"op", JsonValue::CreateStringValue(L"query"));
    response.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(g_latestHistoryRequestId)));
    response.Insert(L"data", data);
    ApplyResponse(winrt::to_string(response.Stringify()));
    winrt::check_hresult(g_panel.rows.size() == 2 ? S_OK : E_FAIL);
    for (auto &row : g_panel.rows) {
        co_await AwaitNativeLoaded(row.autoPreview->viewport);
        row.preview.Foreground(Brush(255, 0, 255));
    }
    const auto a = g_panel.rows[0].autoPreview;
    const auto b = g_panel.rows[1].autoPreview;
    const auto move = [](int hover, int selected) {
        g_panel.history.SelectedIndex(selected);
        g_panel.rows[0].pointerOver = hover == 0;
        g_panel.rows[1].pointerOver = hover == 1;
        UpdateCardPreviewMotion();
    };
    const auto moving = [](std::shared_ptr<vpaste::winui::AutoScrollCardPreview> preview)
        -> winrt::Windows::Foundation::IAsyncOperation<bool> {
        const auto deadline = std::chrono::steady_clock::now() + std::chrono::seconds(2);
        do {
            co_await NextNativeFrame();
            if (preview->viewport.VerticalOffset() >= 32) co_return true;
        } while (std::chrono::steady_clock::now() < deadline);
        co_return false;
    };
    move(0, 0);
    stage = 2581;
    const bool firstMoves = co_await moving(a);
    move(1, 0); // The selected card can still be active when a neighbor is hovered.
    stage = 2582;
    const bool neighborMoves = co_await moving(b);
    const bool overlap = a->viewport.VerticalOffset() > 0 && a->Animating();
    move(1, 1);
    for (int frame = 0; frame < 12 && a->viewport.VerticalOffset() > 0.5; ++frame) co_await NextNativeFrame();
    const bool firstRetired = !a->Animating() && a->viewport.VerticalOffset() <= 0.5;
    move(0, 1);
    stage = 2583;
    const bool returnMoves = co_await moving(a);
    std::fprintf(stderr, "WinUI card scroll switch: first=%d neighbor=%d overlap=%d retired=%d return=%d\n",
        firstMoves, neighborMoves, overlap, firstRetired, returnMoves);
    winrt::check_hresult(firstMoves && neighborMoves && overlap && firstRetired && returnMoves ? S_OK : E_FAIL);
    stage = 2584;
    Media::Imaging::RenderTargetBitmap bitmap;
    co_await bitmap.RenderAsync(g_panel.root);
    const auto pixels = co_await bitmap.GetPixelsAsync();
    std::vector<std::uint8_t> bytes(pixels.Length());
    winrt::Windows::Storage::Streams::DataReader::FromBuffer(pixels).ReadBytes(bytes);
    const auto width = bitmap.PixelWidth(), height = bitmap.PixelHeight();
    winrt::check_hresult(width > 0 && height > 0 ? S_OK : E_FAIL);
    const auto scaleX = width / g_panel.root.ActualWidth();
    const auto scaleY = height / g_panel.root.ActualHeight();
    const auto bounds = [](FrameworkElement const &element) {
        return element.TransformToVisual(g_panel.root).TransformBounds({0, 0,
            static_cast<float>(element.ActualWidth()), static_cast<float>(element.ActualHeight())});
    };
    for (const auto &row : g_panel.rows) {
        const auto viewport = row.autoPreview->viewport;
        const auto body = bounds(viewport), header = bounds(row.header), card = bounds(row.frame);
        const auto top = static_cast<int>(body.Y * scaleY);
        const auto bottom = static_cast<int>((body.Y + body.Height) * scaleY);
        const auto left = std::max(0, static_cast<int>(card.X * scaleX));
        const auto right = std::min(width, static_cast<int>((card.X + card.Width) * scaleX));
        int inside = 0, outside = 0;
        for (int y = 0; y < height; ++y) for (int x = left; x < right; ++x) {
            const auto i = static_cast<std::size_t>((y * width + x) * 4);
            if (bytes[i] < 190 || bytes[i + 1] > 100 || bytes[i + 2] < 190 || bytes[i + 3] < 200) continue;
            if (y >= top && y < bottom) ++inside;
            else if (y < top - 1 || y > bottom) ++outside;
        }
        std::fprintf(stderr, "WinUI moving card pixels: offset=%.1f body=(%.1f,%.1f) header=(%.1f,%.1f) inside=%d outside=%d\n",
            viewport.VerticalOffset(), body.Y, body.Height, header.Y, header.Height, inside, outside);
        winrt::check_hresult(body.Y + 0.5 >= header.Y + header.Height && inside > 0 && outside == 0 ? S_OK : E_FAIL);
    }
    for (int index = 0; index < 6; ++index) {
        move(index % 2, index % 2);
        co_await NextNativeFrame();
    }
    move(-1, -1);
    stage = 2585;
    const auto quietUntil = std::chrono::steady_clock::now() + std::chrono::milliseconds(450);
    do { co_await NextNativeFrame(); } while (std::chrono::steady_clock::now() < quietUntil);
    winrt::check_hresult(!a->Animating() && !b->Animating() &&
        a->viewport.VerticalOffset() <= 0.5 && b->viewport.VerticalOffset() <= 0.5 ? S_OK : E_FAIL);

    move(0, 0);
    stage = 2586;
    const auto bottom = a->viewport.ScrollableHeight();
    const auto loopUntil = std::chrono::steady_clock::now() + std::chrono::seconds(8);
    bool reachedBottom = false, returnedToTop = false, restarted = false;
    do {
        co_await NextNativeFrame();
        const auto offset = a->viewport.VerticalOffset();
        reachedBottom |= offset >= bottom - 1;
        returnedToTop |= reachedBottom && offset <= 0.5;
        restarted = returnedToTop && offset > 8;
    } while (!restarted && std::chrono::steady_clock::now() < loopUntil);
    std::fprintf(stderr, "WinUI card scroll loop: bottom=%d top=%d restarted=%d\n", reachedBottom, returnedToTop, restarted);
    winrt::check_hresult(restarted && !b->Animating() && b->viewport.VerticalOffset() <= 0.5 ? S_OK : E_FAIL);
    move(-1, -1);
}

winrt::Windows::Foundation::IAsyncAction CheckCardContextMenu(
    std::vector<std::string> const &requests, std::uint32_t &stage) {
    using namespace winrt::Microsoft::UI::Xaml;
    using namespace winrt::Microsoft::UI::Xaml::Controls;
    using namespace winrt::Windows::Data::Json;
    const auto reply = [](JsonObject const &response) {
        response.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(g_latestHistoryRequestId)));
        ApplyResponse(winrt::to_string(response.Stringify()));
    };
    const auto menuFor = [](std::size_t index) { return EnsureCardContextMenu(g_panel.rows[index], g_hashes[index]); };
    const auto find = [](auto const &items, auto const &label) -> MenuFlyoutItemBase {
        for (const auto &item : items) {
            if (const auto command = item.template try_as<MenuFlyoutItem>(); command && command.Text() == label) return item;
            if (const auto submenu = item.template try_as<MenuFlyoutSubItem>(); submenu && submenu.Text() == label) return item;
        }
        return nullptr;
    };
    const auto closeMenu = [](MenuFlyout const &popup) -> winrt::Windows::Foundation::IAsyncAction {
        const auto first = FindCardMenuCommand(popup, L"Preview");
        if (!popup.IsOpen() && !first.IsLoaded()) co_return;
        if (popup.IsOpen()) popup.Hide();
        // Invocation can start light dismissal before IsOpen and the visual tree agree.
        for (int frame = 0; frame < 60 && (popup.IsOpen() || first.IsLoaded()); ++frame)
            co_await NextNativeFrame();
        winrt::check_hresult(!popup.IsOpen() && !first.IsLoaded() ? S_OK : E_FAIL);
        // The inactive desktop can still be finishing the popup's focus handoff.
        const winrt::apartment_context ui;
        co_await winrt::resume_after(std::chrono::milliseconds(180));
        co_await ui;
    };
    const auto awaitActionDismissal = [](MenuFlyout const &menu) -> winrt::Windows::Foundation::IAsyncAction {
        for (int frame = 0; frame < 60 && menu.IsOpen(); ++frame) co_await NextNativeFrame();
        winrt::check_hresult(!menu.IsOpen() ? S_OK : E_FAIL);
    };
    const auto invoke = [](FrameworkElement const &item) {
        winrt::check_hresult(item ? S_OK : E_FAIL);
        Automation::Peers::FrameworkElementAutomationPeer::CreatePeerForElement(item)
            .GetPattern(Automation::Peers::PatternInterface::Invoke)
            .as<Automation::Provider::IInvokeProvider>().Invoke();
    };
    const auto expandTags = [](MenuFlyout const &menu) {
        ExpandCardMenuBranch(FindCardMenuCommand(menu, L"Tags"));
    };
    const auto checkCardIcon = [](Grid const &host, double size, bool expectAccent) {
        winrt::check_hresult(host && host.Width() == size && host.Height() == size && !host.IsHitTestVisible() &&
            host.Children().Size() == (expectAccent ? 2u : 1u) ? S_OK : E_FAIL);
        const auto base = host.Children().GetAt(0).try_as<PathIcon>();
        winrt::check_hresult(base && base.Name() == L"CardIconBase" && base.Width() == size && base.Height() == size &&
            base.Data() && base.ReadLocalValue(IconElement::ForegroundProperty()) == DependencyProperty::UnsetValue()
            ? S_OK : E_FAIL);
        const auto checkLayer = [&](PathIcon const &layer, double &minX, double &minY, double &maxX, double &maxY) {
            const auto transform = layer.Data().Transform().as<Media::ScaleTransform>();
            const auto box = layer.Data().Bounds();
            if (box.X < -0.01 || box.Y < -0.01 || box.X + box.Width > size + 0.01 || box.Y + box.Height > size + 0.01)
                std::fprintf(stderr, "WinUI card icon layer outside optical bounds: size=%.0f box %.2f,%.2f %.2fx%.2f\n",
                    size, box.X, box.Y, box.Width, box.Height);
            winrt::check_hresult(std::abs(transform.ScaleX() - size / 24) < 0.0001 &&
                std::abs(transform.ScaleY() - size / 24) < 0.0001 &&
                box.X >= -0.01 && box.Y >= -0.01 && box.X + box.Width <= size + 0.01 && box.Y + box.Height <= size + 0.01
                ? S_OK : E_FAIL);
            minX = std::min(minX, static_cast<double>(box.X));
            minY = std::min(minY, static_cast<double>(box.Y));
            maxX = std::max(maxX, static_cast<double>(box.X + box.Width));
            maxY = std::max(maxY, static_cast<double>(box.Y + box.Height));
        };
        double minX = size, minY = size, maxX = 0, maxY = 0;
        checkLayer(base, minX, minY, maxX, maxY);
        if (expectAccent) {
            const auto accent = host.Children().GetAt(1).try_as<PathIcon>();
            winrt::check_hresult(accent && accent.Name() == L"CardIconAccent" &&
                accent.Width() == size && accent.Height() == size && accent.Data() ? S_OK : E_FAIL);
            checkLayer(accent, minX, minY, maxX, maxY);
        }
        winrt::check_hresult(std::max(maxX - minX, maxY - minY) >= size * 0.68 ? S_OK : E_FAIL);
    };
    const auto iconColor = [](Control const &command) {
        return CardCommandIconLayer(command, L"CardIconBase").Foreground().as<Media::SolidColorBrush>().Color();
    };
    const auto accentColor = [](Control const &command) {
        return CardCommandIconLayer(command, L"CardIconAccent").Foreground().as<Media::SolidColorBrush>().Color();
    };
    const auto tagsReply = [](const wchar_t *payload) {
        auto response = JsonObject::Parse(payload);
        response.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(g_latestTagsRequestId)));
        ApplyResponse(winrt::to_string(response.Stringify()));
    };
    const auto sent = [&](std::size_t from, const wchar_t *op, const wchar_t *hash) {
        return std::count_if(requests.begin() + from, requests.end(), [&](auto const &bytes) {
            const auto req = JsonObject::Parse(winrt::to_hstring(bytes));
            return req.GetNamedString(L"op") == op && req.GetNamedString(L"hash", L"") == hash;
        });
    };
    const auto requestFor = [&](std::size_t from, const wchar_t *op, const wchar_t *hash) {
        for (auto it = requests.begin() + from; it != requests.end(); ++it) {
            const auto request = JsonObject::Parse(winrt::to_hstring(*it));
            if (request.GetNamedString(L"op") == op && request.GetNamedString(L"hash", L"") == hash) return request;
        }
        winrt::throw_hresult(E_FAIL);
    };
    WindowProc(g_panel.window, kSetLanguage, true, 0);
    RequestHistory();
    const auto response = JsonObject::Parse(LR"({"op":"query","data":{"items":[
        {"id":101,"hash":"menu-text","itemType":"Text","previewText":"Menu text"},
        {"id":102,"hash":"menu-image","itemType":"Image","previewText":"Menu image"},
        {"hash":"menu-file","itemType":"File","previewText":"Menu file"},
        {"hash":"menu-link","itemType":"Link","previewText":"https://example.com"},
        {"hash":"menu-color","itemType":"Color","previewText":"#0B86FF"},
        {"hash":"menu-text-file","itemType":"TextFile","previewText":"Long text"}
    ]}})");
    reply(response);
    const auto finishDelete = [](const wchar_t *failure) {
        JsonObject response;
        response.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(g_historyRemovalRequest)));
        response.Insert(L"op", JsonValue::CreateStringValue(L"delete"));
        response.Insert(L"error", JsonValue::CreateStringValue(failure));
        ApplyResponse(winrt::to_string(response.Stringify()));
    };
    const auto primaryButton = [&](auto const &self, DependencyObject const &element) -> Button {
        if (const auto button = element.try_as<Button>(); button && button.Name() == L"PrimaryButton") return button;
        for (int i = 0; i < Media::VisualTreeHelper::GetChildrenCount(element); ++i)
            if (const auto button = self(self, Media::VisualTreeHelper::GetChild(element, i))) return button;
        return nullptr;
    };
    auto before = requests.size();
    if (!GetEnvironmentVariableW(L"VPASTE_WINUI_CARD_ASYNC_CHECK", nullptr, 0)) {
        stage = 271;
        winrt::check_hresult(g_panel.rows.size() == 6 ? S_OK : E_FAIL);
        // Direct mutations must re-read history even when the tab catalogue is unchanged.
        for (auto op : {L"assignTag", L"removeTag", L"clearTags"}) {
            for (bool reject : {false, true}) {
                JsonObject mutation;
                mutation.Insert(L"op", JsonValue::CreateStringValue(op));
                const auto id = SendRequest(op, L"menu-text", false, 9);
                mutation.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(id)));
                if (reject) mutation.Insert(L"error", JsonValue::CreateStringValue(L"Controlled tag write failure"));
                else mutation.Insert(L"data", JsonObject{});
                const auto beforeQuery = g_latestQueryId;
                ApplyResponse(winrt::to_string(mutation.Stringify()));
                winrt::check_hresult(id && g_latestQueryId > beforeQuery && g_panel.feedback.IsOpen() &&
                    g_panel.feedback.Message() == (reject ? L"Controlled tag write failure" : L"Tags updated") ? S_OK : E_FAIL);
                const auto refreshed = g_latestQueryId;
                ApplyResponse(winrt::to_string(mutation.Stringify()));
                winrt::check_hresult(refreshed == g_latestQueryId ? S_OK : E_FAIL);
                reply(response);
            }
        }
        stage = 27102;
        for (std::size_t i = 0; i < g_panel.rows.size(); ++i) {
            const auto popup = menuFor(i);
            const auto items = popup.Items();
            const auto row = items.GetAt(items.Size() - 1);
            const auto shortcuts = CardShortcutGrid(popup);
            const auto buttons = shortcuts.Children();
            const auto paste = buttons.GetAt(0).as<Button>();
            const auto preview = items.GetAt(items.Size() - 3).as<MenuFlyoutItem>();
            const auto deletion = buttons.GetAt(buttons.Size() - 1).as<Button>();
            for (const auto &button : buttons) checkCardIcon(CardCommandIconHost(button.as<Button>()), 18, true);
            for (std::uint32_t index = 0; index < items.Size() - 1; ++index) {
                if (const auto host = CardCommandIconHost(items.GetAt(index))) checkCardIcon(host, 16, true);
            }
            winrt::check_hresult(!popup.AreOpenCloseAnimationsEnabled() &&
                Automation::AutomationProperties::GetAccessibilityView(row) == Automation::Peers::AccessibilityView::Raw &&
                shortcuts.XYFocusKeyboardNavigation() == Input::XYFocusKeyboardNavigationMode::Enabled &&
                items.GetAt(items.Size() - 2).try_as<MenuFlyoutSeparator>() &&
                Automation::AutomationProperties::GetName(paste) == L"Copy and paste" &&
                winrt::unbox_value<winrt::hstring>(ToolTipService::GetToolTip(paste)) == L"Copy and paste (Enter)" &&
                preview.Text() == L"Preview" && preview.KeyboardAcceleratorTextOverride() == L"Space" &&
                !FindCardMenuCommand(popup, L"Copy") && !FindCardMenuCommand(popup, L"Copy as plain text") &&
                !FindCardMenuCommand(popup, L"Add to paste queue") &&
                Automation::AutomationProperties::GetName(deletion) == L"Delete record" &&
                winrt::unbox_value<winrt::hstring>(ToolTipService::GetToolTip(deletion)) == L"Delete record (Delete)" ? S_OK : E_FAIL);
        }
        stage = 27103;
        const auto findCommand = FindCardMenuCommand;
        const auto ocr = findCommand(menuFor(1), L"Recognize text in image");
        const auto pasteBase = CardCommandIconLayer(findCommand(menuFor(0), L"Copy and paste"), L"CardIconBase").Data().as<Media::PathGeometry>();
        const auto pasteAccent = CardCommandIconLayer(findCommand(menuFor(0), L"Copy and paste"), L"CardIconAccent").Data().as<Media::PathGeometry>();
        const auto plainBase = CardCommandIconLayer(findCommand(menuFor(0), L"Paste as plain text"), L"CardIconBase").Data().as<Media::PathGeometry>();
        const auto plainAccent = CardCommandIconLayer(findCommand(menuFor(0), L"Paste as plain text"), L"CardIconAccent").Data().as<Media::PathGeometry>();
        const auto folderBase = CardCommandIconLayer(findCommand(menuFor(2), L"Copy containing folder"), L"CardIconBase").Data().as<Media::PathGeometry>();
        const auto favoriteAccent = CardCommandIconLayer(findCommand(menuFor(0), L"Add favorite"), L"CardIconAccent");
        winrt::check_hresult(findCommand(menuFor(0), L"Edit text") && ocr && CardCommandIconLayer(ocr, L"CardIconAccent") &&
            favoriteAccent && findCommand(menuFor(2), L"Open containing folder") &&
            findCommand(menuFor(3), L"Paste as plain text") && CardMenuBranch(menuFor(4), L"Copy color as") &&
            findCommand(menuFor(5), L"Edit text") &&
            pasteBase.Figures().GetAt(0).StartPoint() == plainBase.Figures().GetAt(0).StartPoint() &&
            pasteAccent.Figures().GetAt(0).StartPoint() != plainAccent.Figures().GetAt(0).StartPoint() &&
            plainBase.Figures().GetAt(0).StartPoint() != folderBase.Figures().GetAt(0).StartPoint() ? S_OK : E_FAIL);
        const auto bounds = [](FrameworkElement const &element) {
            return Automation::Peers::FrameworkElementAutomationPeer::CreatePeerForElement(element).GetBoundingRectangle();
        };
        const auto findShortcutText = [](auto const &self, DependencyObject const &node, winrt::hstring const &text) -> TextBlock {
            if (const auto label = node.try_as<TextBlock>(); label && label.Text() == text) return label;
            for (int child = 0; child < Media::VisualTreeHelper::GetChildrenCount(node); ++child)
                if (const auto label = self(self, Media::VisualTreeHelper::GetChild(node, child), text)) return label;
            return nullptr;
        };
        stage = 27104;
        for (const auto index : {0u, 1u, 2u, 4u}) {
            g_panel.history.ScrollIntoView(g_panel.history.Items().GetAt(index));
            co_await NextNativeFrame();
            const auto surface = g_panel.rows[index].surface;
            const auto popup = menuFor(index);
            co_await AwaitNativeLoaded(surface);
            const auto initialPopups = Media::VisualTreeHelper::GetOpenPopupsForXamlRoot(g_panel.root.XamlRoot()).Size();
            ShowCardContextMenu(popup, surface, {winrt::Windows::Foundation::Point{
                static_cast<float>(surface.ActualWidth() * 0.5), static_cast<float>(surface.ActualHeight() - 16)}});
            co_await NextNativeFrame();
            std::vector<const wchar_t *> secondaryLabels;
            if (index == 2) secondaryLabels.push_back(L"Open containing folder");
            if (index == 4) secondaryLabels.push_back(L"Copy color as");
            secondaryLabels.push_back(L"Tags");
            if (index == 0 || index == 4) secondaryLabels.push_back(L"Edit text");
            if (index == 1) secondaryLabels.push_back(L"Recognize text in image");
            secondaryLabels.push_back(L"Preview");
            float secondaryBottom = -INFINITY;
            for (const auto label : secondaryLabels) {
                const auto command = findCommand(popup, label);
                co_await AwaitNativeLoaded(command);
                const auto rect = bounds(command);
                std::fwprintf(stderr, L"WinUI card secondary %ls: y=%.1f h=%.1f\n", label, rect.Y, rect.Height);
                winrt::check_hresult(rect.Height > 0 && rect.Y >= secondaryBottom - 1 ? S_OK : E_FAIL);
                secondaryBottom = rect.Y + rect.Height;
            }
            std::vector<const wchar_t *> primaryLabels{L"Copy and paste"};
            if (index == 0) primaryLabels.push_back(L"Paste as plain text");
            if (index == 2) primaryLabels.push_back(L"Copy containing folder");
            primaryLabels.push_back(L"Pin");
            primaryLabels.push_back(L"Add favorite");
            primaryLabels.push_back(L"Delete record");
            const auto firstButton = findCommand(popup, primaryLabels.front());
            co_await AwaitNativeLoaded(firstButton);
            const auto lastButton = findCommand(popup, primaryLabels.back());
            co_await AwaitNativeLoaded(lastButton);
            const auto firstRect = bounds(firstButton);
            const auto primaryColor = iconColor(firstButton);
            const auto grid = CardShortcutGrid(popup);
            Controls::MenuFlyoutPresenter presenter{nullptr};
            for (DependencyObject node = grid; node && !presenter; node = Media::VisualTreeHelper::GetParent(node))
                presenter = node.try_as<MenuFlyoutPresenter>();
            const auto popupCount = Media::VisualTreeHelper::GetOpenPopupsForXamlRoot(g_panel.root.XamlRoot()).Size();
            winrt::check_hresult(presenter && presenter.MinWidth() >= 220 && presenter.CornerRadius().TopLeft > 0 &&
                presenter.IsDefaultShadowEnabled() &&
                popupCount == initialPopups + 1 ? S_OK : E_FAIL);
            const auto actionWidth = grid.ActualWidth() / primaryLabels.size();
            float rightEdge = firstRect.X;
            double expectedCenter = actionWidth / 2;
            winrt::check_hresult(grid.Children().Size() == primaryLabels.size() ? S_OK : E_FAIL);
            for (const auto label : primaryLabels) {
                const auto command = findCommand(popup, label).as<Button>();
                co_await AwaitNativeLoaded(command);
                const auto rect = bounds(command);
                const auto layoutX = command.TransformToVisual(grid).TransformPoint({0, 0}).X;
                const auto width = command.ActualWidth();
                std::fwprintf(stderr, L"WinUI card primary %ls: x=%.1f y=%.1f layoutX=%.1f width=%.1f\n",
                    label, rect.X, rect.Y, layoutX, width);
                // The star columns are equal before XAML rounds them to the current DPI.
                winrt::check_hresult(rect.Height > 0 && std::abs(layoutX + width / 2 - expectedCenter) <= 1 &&
                    width >= 38 && width <= 46 && std::abs(command.ActualHeight() - 38) <= 1 &&
                    std::abs(rect.Y - firstRect.Y) < 1 && rect.Y >= secondaryBottom - 1 &&
                    Automation::AutomationProperties::GetName(command) == label && iconColor(command) == primaryColor ? S_OK : E_FAIL);
                CheckIconScale(command, presenter, command.Content().as<FrameworkElement>());
                expectedCenter += actionWidth;
                rightEdge = rect.X + rect.Width;
            }
            const auto previewRect = bounds(findCommand(popup, L"Preview"));
            const auto leftInset = firstRect.X - previewRect.X;
            const auto rightInset = previewRect.X + previewRect.Width - rightEdge;
            std::fprintf(stderr, "WinUI card primary insets: left=%.1f right=%.1f\n", leftInset, rightInset);
            winrt::check_hresult(std::abs(rightInset - leftInset) < 2 && leftInset > 0 && rightInset > 0 &&
                NativeControlOwnsKeys(firstButton) ? S_OK : E_FAIL);
            if (index == 0) {
                const auto f2 = findShortcutText(findShortcutText, findCommand(popup, L"Edit text"), L"F2");
                const auto space = findShortcutText(findShortcutText, findCommand(popup, L"Preview"), L"Space");
                winrt::check_hresult(f2 && space && f2.ActualWidth() > 0 && space.ActualWidth() > 0 ? S_OK : E_FAIL);
                const auto right = [presenter](TextBlock const &glyphs) {
                    return glyphs.TransformToVisual(presenter).TransformPoint({static_cast<float>(glyphs.ActualWidth()), 0}).X;
                };
                std::fprintf(stderr, "WinUI card single popup=%u shortcut right F2=%.1f Space=%.1f\n",
                    popupCount - initialPopups, right(f2), right(space));
                winrt::check_hresult(std::abs(right(f2) - right(space)) <= 1 ? S_OK : E_FAIL);
            }
            for (const auto label : secondaryLabels) {
                const auto command = findCommand(popup, label);
                if (command.IsEnabled()) winrt::check_hresult(iconColor(command) == primaryColor ? S_OK : E_FAIL);
            }
            co_await closeMenu(popup);
        }
        stage = 27101;
        const auto previousTheme = g_themeMode;
        const bool contrastMode = vpaste::winui::HighContrastEnabled();
        winrt::Windows::UI::Color lightBaseColor{}, darkBaseColor{}, lightAccentColor{}, darkAccentColor{};
        g_panel.history.ScrollIntoView(g_panel.history.Items().GetAt(0));
        for (const auto theme : {1u, 2u}) {
            WindowProc(g_panel.window, kSetTheme, theme, 0);
            co_await NextNativeFrame();
            const auto popup = menuFor(0);
            popup.ShowAt(g_panel.rows[0].surface);
            const auto primary = findCommand(popup, L"Copy and paste");
            const auto favoriteBtn = findCommand(popup, L"Add favorite");
            const auto secondary = findCommand(popup, L"Preview");
            co_await AwaitNativeLoaded(primary);
            co_await AwaitNativeLoaded(favoriteBtn);
            co_await AwaitNativeLoaded(secondary);
            co_await NextNativeFrame();
            const auto normal = iconColor(primary);
            const auto normalAccent = accentColor(primary);
            const auto favAccent = accentColor(favoriteBtn);
            const auto previewAccent = accentColor(secondary);
            const auto expectedSystemAccent = Application::Current().Resources()
                .Lookup(winrt::box_value(theme == 1 ? L"SystemAccentColorDark2" : L"SystemAccentColorLight3"))
                .as<winrt::Windows::UI::Color>();
            std::fwprintf(stderr,
                L"WinUI duotone theme=%u base=(%u,%u,%u,%u) accent=(%u,%u,%u,%u) expectedAccent=(%u,%u,%u,%u)\n",
                theme, normal.R, normal.G, normal.B, normal.A,
                normalAccent.R, normalAccent.G, normalAccent.B, normalAccent.A,
                expectedSystemAccent.R, expectedSystemAccent.G, expectedSystemAccent.B, expectedSystemAccent.A);
            winrt::check_hresult(favAccent == normalAccent && previewAccent == normalAccent ? S_OK : E_FAIL);
            if (!contrastMode) {
                winrt::check_hresult(normalAccent != normal && normalAccent == expectedSystemAccent ? S_OK : E_FAIL);
            } else {
                winrt::check_hresult(normalAccent == normal ? S_OK : E_FAIL);
            }
            if (theme == 1) { lightBaseColor = normal; lightAccentColor = normalAccent; }
            else { darkBaseColor = normal; darkAccentColor = normalAccent; }
            for (const auto state : {L"Normal", L"PointerOver", L"Pressed", L"Disabled"}) {
                winrt::check_hresult(VisualStateManager::GoToState(primary, state, false) &&
                    VisualStateManager::GoToState(secondary, state, false) ? S_OK : E_FAIL);
                co_await NextNativeFrame();
                const auto color = iconColor(primary);
                const auto overflowColor = iconColor(secondary);
                const auto primaryAcc = accentColor(primary);
                const auto secondaryAcc = accentColor(secondary);
                std::fwprintf(stderr,
                    L"WinUI card icon theme=%u state=%ls primary=(%u,%u,%u,%u) secondary=(%u,%u,%u,%u) accentP=(%u,%u,%u,%u) accentS=(%u,%u,%u,%u)\n",
                    theme, state, color.R, color.G, color.B, color.A,
                    overflowColor.R, overflowColor.G, overflowColor.B, overflowColor.A,
                    primaryAcc.R, primaryAcc.G, primaryAcc.B, primaryAcc.A,
                    secondaryAcc.R, secondaryAcc.G, secondaryAcc.B, secondaryAcc.A);
                const bool isDisabled = std::wstring_view{state} == L"Disabled";
                winrt::check_hresult(color == overflowColor && primaryAcc == secondaryAcc &&
                    (!isDisabled || (color != normal && primaryAcc == color && secondaryAcc == overflowColor)) ? S_OK : E_FAIL);
                if (!isDisabled && !contrastMode) {
                    winrt::check_hresult(primaryAcc != color && secondaryAcc != overflowColor ? S_OK : E_FAIL);
                }
            }
            VisualStateManager::GoToState(primary, L"Normal", false);
            VisualStateManager::GoToState(secondary, L"Normal", false);
            co_await closeMenu(popup);
        }
        if (!contrastMode) {
            winrt::check_hresult(lightBaseColor != darkBaseColor && lightAccentColor != darkAccentColor ? S_OK : E_FAIL);
        }
        // 验证真实禁用项（Export image… 初始禁用）点睛层自动回退到与 baseLayer 相同的禁用色 RGBA，恢复可用后重获强调色。
        stage = 27105;
        g_panel.history.ScrollIntoView(g_panel.history.Items().GetAt(1));
        co_await NextNativeFrame();
        {
            const auto imagePopup = menuFor(1);
            const auto exportCommand = findCommand(imagePopup, L"Export image…");
            imagePopup.ShowAt(g_panel.rows[1].surface);
            co_await AwaitNativeLoaded(exportCommand);
            co_await NextNativeFrame();
            const auto disabledBase = iconColor(exportCommand);
            const auto disabledAccent = accentColor(exportCommand);
            std::fwprintf(stderr,
                L"WinUI duotone disabled ExportImage: enabled=%d base=(%u,%u,%u,%u) accent=(%u,%u,%u,%u)\n",
                exportCommand.IsEnabled() ? 1 : 0,
                disabledBase.R, disabledBase.G, disabledBase.B, disabledBase.A,
                disabledAccent.R, disabledAccent.G, disabledAccent.B, disabledAccent.A);
            winrt::check_hresult(!exportCommand.IsEnabled() && disabledAccent == disabledBase ? S_OK : E_FAIL);
            co_await closeMenu(imagePopup);
            vpaste::winui::UpdateCardActions(imagePopup, g_panel.rows[1].menu,
                JsonObject::Parse(LR"({"canExportImage":true})"), g_hashes[1], GuardedCardAction({g_hashes[1], g_panel.rows[1].recordId}));
            imagePopup.ShowAt(g_panel.rows[1].surface);
            co_await AwaitNativeLoaded(exportCommand);
            co_await NextNativeFrame();
            const auto enabledBase = iconColor(exportCommand);
            const auto enabledAccent = accentColor(exportCommand);
            winrt::check_hresult(exportCommand.IsEnabled() &&
                (contrastMode ? enabledAccent == enabledBase : enabledAccent != enabledBase) ? S_OK : E_FAIL);
            co_await closeMenu(imagePopup);
            // 恢复禁用初始态，保持后续探针上下文干净。
            exportCommand.IsEnabled(false);
        }
        // 当显式指定截图输出目录时，采集浅色/深色下文本(含F3收藏)、图片(含取消收藏与OCR)、文件(含CopyFolder/OpenFolder)真实菜单渲染图。
        {
            wchar_t cardArtifactDir[MAX_PATH]{};
            const auto dirLen = GetEnvironmentVariableW(L"VPASTE_WINUI_CARD_MENU_ARTIFACT_DIR", cardArtifactDir, MAX_PATH);
            if (dirLen > 0 && dirLen < MAX_PATH) {
                const auto folder = co_await winrt::Windows::Storage::StorageFolder::GetFolderFromPathAsync(cardArtifactDir);
                const auto findPresenter = [](MenuFlyout const &popup) -> MenuFlyoutPresenter {
                    for (DependencyObject node = CardShortcutGrid(popup); node; node = Media::VisualTreeHelper::GetParent(node)) {
                        if (const auto presenter = node.try_as<MenuFlyoutPresenter>()) return presenter;
                    }
                    return nullptr;
                };
                const bool prevImgFav = g_panel.rows[1].favorite;
                g_panel.rows[1].favorite = true;
                vpaste::winui::UpdateCardActions(menuFor(1), g_panel.rows[1].menu,
                    JsonObject::Parse(LR"({"canExportImage":true})"), g_hashes[1],
                    GuardedCardAction({g_hashes[1], g_panel.rows[1].recordId}));
                struct CardCaptureCase { std::size_t index; const wchar_t *slug; };
                for (const auto theme : {1u, 2u}) {
                    WindowProc(g_panel.window, kSetTheme, theme, 0);
                    co_await NextNativeFrame();
                    const wchar_t *themeSlug = theme == 1 ? L"light" : L"dark";
                    for (const auto &item : std::array<CardCaptureCase, 3>{
                             CardCaptureCase{0, L"text"},
                             CardCaptureCase{1, L"image"},
                             CardCaptureCase{2, L"file"}}) {
                        g_panel.history.ScrollIntoView(g_panel.history.Items().GetAt(item.index));
                        co_await NextNativeFrame();
                        const auto surface = g_panel.rows[item.index].surface;
                        const auto popup = menuFor(item.index);
                        co_await AwaitNativeLoaded(surface);
                        ShowCardContextMenu(popup, surface, {winrt::Windows::Foundation::Point{
                            static_cast<float>(surface.ActualWidth() * 0.5), static_cast<float>(surface.ActualHeight() - 16)}});
                        co_await AwaitNativeLoaded(FindCardMenuCommand(popup, L"Preview"));
                        co_await NextNativeFrame();
                        if (const auto presenter = findPresenter(popup)) {
                            const auto fileName = std::wstring{L"card-menu-"} + item.slug + L"-" + themeSlug + L".png";
                            co_await CaptureNativeView(presenter, folder, winrt::hstring{fileName});
                        }
                        co_await closeMenu(popup);
                    }
                }
                g_panel.rows[1].favorite = prevImgFav;
                if (const auto exportCmd = findCommand(menuFor(1), L"Export image…")) exportCmd.IsEnabled(false);
            }
        }
        WindowProc(g_panel.window, kSetTheme, previousTheme, 0);
        stage = 2711;
        const auto colors = menuFor(4);
        const auto colorSurface = g_panel.rows[4].surface;
        const auto colorCommand = findCommand(colors, L"Copy color as");
        colors.ShowAt(colorSurface);
        co_await AwaitNativeLoaded(colorCommand);
        winrt::check_hresult(!colorCommand.IsEnabled() ? S_OK : E_FAIL);
        UpdateCardActions(colors, g_panel.rows[4].menu, JsonObject::Parse(LR"JSON({"colorFormats":[
            {"format":"HEX","value":"#0B86FF"},{"format":"RGB","value":"rgb(11, 134, 255)"},
            {"format":"HSL","value":"hsl(210, 100%, 52%)"},{"format":"CMYK","value":"cmyk(96%, 47%, 0%, 0%)"}
        ]})JSON"), L"menu-color", SendCardAction);
        ExpandCardMenuBranch(colorCommand);
        const auto formats = CardMenuBranch(colors, L"Copy color as").Items();
        const auto cmyk = formats.GetAt(3).as<MenuFlyoutItem>();
        co_await AwaitNativeLoaded(cmyk);
        winrt::check_hresult(formats.Size() == 4 && cmyk.Text().starts_with(L"CMYK") ? S_OK : E_FAIL);
        before = requests.size();
        invoke(cmyk);
        co_await awaitActionDismissal(colors);
        winrt::check_hresult(sent(before, L"copyColor", L"menu-color") == 1 &&
            requestFor(before, L"copyColor", L"menu-color").GetNamedString(L"argument") == L"CMYK" ? S_OK : E_FAIL);
        co_await closeMenu(colors);
        g_panel.history.ScrollIntoView(g_panel.history.Items().GetAt(0));
        co_await NextNativeFrame();
        stage = 272;
        auto menu = menuFor(0);
        auto target = g_panel.rows[0].surface;
        co_await AwaitNativeLoaded(target);
        for (const auto key : {VK_APPS, VK_F10}) {
            g_panel.history.SelectedIndex(0);
            winrt::check_hresult(HandleMainKey({.key = static_cast<std::uint32_t>(key), .shift = key == VK_F10}) ? S_OK : E_FAIL);
            const auto paste = CardShortcutGrid(menu).Children().GetAt(0).as<Button>();
            co_await AwaitNativeLoaded(paste);
            for (int frame = 0; frame < 12 && paste.FocusState() != FocusState::Keyboard; ++frame) co_await NextNativeFrame();
            std::fprintf(stderr, "WinUI card keyboard key=0x%02X pasteFocus=%d\n", key, static_cast<int>(paste.FocusState()));
            winrt::check_hresult(menu.IsOpen() && paste.FocusState() == FocusState::Keyboard ? S_OK : E_FAIL);
            co_await closeMenu(menu);
        }
        const auto show = [&]() -> winrt::Windows::Foundation::IAsyncAction {
            co_await closeMenu(menu);
            const auto first = CardShortcutGrid(menu).Children().GetAt(0).as<Button>();
            menu.ShowAt(target);
            co_await AwaitNativeLoaded(first);
            winrt::check_hresult(menu.IsOpen() ? S_OK : E_FAIL);
        };
        const auto reconcileFailedDeletes = [&] {
            g_historyRemovalTimer.Stop();
            RequestHistory(true, true);
            reply(response);
            menu = menuFor(0);
            target = g_panel.rows[0].surface;
        };
        co_await show();
        const auto loading = CardMenuBranch(menu, L"Tags");
        const auto unavailable = find(loading.Items(), L"Loading tags…").try_as<MenuFlyoutItem>();
        winrt::check_hresult(unavailable && !unavailable.IsEnabled() &&
            !findCommand(menu, L"Create and assign tag…") ? S_OK : E_FAIL);
        co_await closeMenu(menu);
        stage = 2721;
        tagsReply(LR"({"op":"tags","error":"Controlled catalogue failure"})");
        co_await show();
        const auto failed = CardMenuBranch(menu, L"Tags");
        expandTags(menu);
        co_await NextNativeFrame();
        const auto retryTags = find(failed.Items(), L"Try again").as<MenuFlyoutItem>();
        co_await AwaitNativeLoaded(retryTags);
        const auto beforeRetry = g_latestTagsRequestId;
        winrt::check_hresult(!find(failed.Items(), L"Could not load tags").as<MenuFlyoutItem>().IsEnabled() &&
            retryTags.IsEnabled() && !find(failed.Items(), L"Create and assign tag…") ? S_OK : E_FAIL);
        {
            bool closed = false;
            const auto observer = menu.Closed(winrt::auto_revoke, [&](auto const &, auto const &) { closed = true; });
            invoke(retryTags);
            co_await NextNativeFrame();
            for (int frame = 0; frame < 60 && !closed; ++frame) co_await NextNativeFrame();
            winrt::check_hresult(closed ? S_OK : E_FAIL);
        }
        winrt::check_hresult(g_latestTagsRequestId > beforeRetry && !g_recordTagsLoaded && !g_recordTagsFailed ? S_OK : E_FAIL);
        co_await closeMenu(menu);

        // Tags can arrive after history or change without replacing a retained card.
        stage = 2723;
        tagsReply(LR"({"op":"tags","data":{"items":[{"id":9,"name":"Work"},{"id":10,"name":"Notes"}]}})");
        // SWR 缓存保留：已加载过标签后再次调用 RefreshTags() 不可清空 g_recordTagsLoaded，右键菜单标签子项瞬间直出。
        const auto beforeSwrRefresh = g_latestTagsRequestId;
        RefreshTags();
        winrt::check_hresult(g_latestTagsRequestId > beforeSwrRefresh && g_recordTagsLoaded && !g_recordTagsFailed ? S_OK : E_FAIL);
        co_await show();
        const auto assigned = CardMenuBranch(menu, L"Tags");
        if (!assigned || assigned.Items().Size() != 3) std::fprintf(stderr,
            "WinUI card tags: menuOpen=%d, loaded=%d, knownTags=%zu, submenuItems=%u\n",
            menu.IsOpen(), g_recordTagsLoaded, g_tagIds.size(), assigned ? assigned.Items().Size() : 0);
        winrt::check_hresult(assigned && assigned.Items().Size() == 3 &&
            !find(assigned.Items(), L"Loading tags…") &&
            !assigned.Items().GetAt(0).as<ToggleMenuFlyoutItem>().IsChecked() &&
            !findCommand(menu, L"Create and assign tag…") ? S_OK : E_FAIL);
        co_await closeMenu(menu);
        stage = 273;
        g_panel.rows[0].tagIds = {9};
        co_await show();
        const auto tagMenu = CardMenuBranch(menu, L"Tags");
        const auto tags = tagMenu.Items();
        winrt::check_hresult(tags.GetAt(0).as<ToggleMenuFlyoutItem>().IsChecked() &&
            !tags.GetAt(1).as<ToggleMenuFlyoutItem>().IsChecked() &&
            tags.GetAt(tags.Size() - 1).as<MenuFlyoutItem>().Text() == L"Remove all assigned tags" &&
            !findCommand(menu, L"Remove all assigned tags") ? S_OK : E_FAIL);
        stage = 2731;
        expandTags(menu);
        co_await NextNativeFrame();
        co_await AwaitNativeLoaded(tags.GetAt(tags.Size() - 1));
        for (const bool wasAssigned : {true, false}) {
            stage = wasAssigned ? 2732 : 2733;
            const auto toggle = tags.GetAt(wasAssigned ? 0 : 1).as<ToggleMenuFlyoutItem>();
            before = requests.size();
            toggle.IsChecked(!wasAssigned);
            const auto op = wasAssigned ? L"removeTag" : L"assignTag";
            winrt::check_hresult(toggle.IsChecked() == wasAssigned && sent(before, op, L"menu-text") == 1 &&
                requestFor(before, op, L"menu-text").GetNamedNumber(L"tagId") == (wasAssigned ? 9 : 10) ? S_OK : E_FAIL);
        }
        stage = 2734;
        before = requests.size();
        {
            bool closed = false;
            const auto observer = menu.Closed(winrt::auto_revoke, [&](auto const &, auto const &) { closed = true; });
            invoke(tags.GetAt(tags.Size() - 1));
            co_await NextNativeFrame();
            for (int frame = 0; frame < 60 && !closed; ++frame) co_await NextNativeFrame();
            winrt::check_hresult(closed ? S_OK : E_FAIL);
        }
        winrt::check_hresult(sent(before, L"clearTags", L"menu-text") == 1 ? S_OK : E_FAIL);
        // 二级子菜单触发轻关闭时 IsOpen/IsLoaded 可能在单帧内同步归零，显式等完非激活桌面焦点交接窗口。
        {
            const winrt::apartment_context ui;
            co_await winrt::resume_after(std::chrono::milliseconds(180));
            co_await ui;
        }
        co_await closeMenu(menu);
        stage = 2735;
        tagsReply(LR"({"op":"tags","data":{"items":[{"id":10,"name":"Renamed"}]}})");
        co_await show();
        const auto remaining = CardMenuBranch(menu, L"Tags").Items();
        winrt::check_hresult(remaining.Size() == 2 &&
            remaining.GetAt(0).as<ToggleMenuFlyoutItem>().Text() == L"Renamed" ? S_OK : E_FAIL);
        co_await closeMenu(menu);

        stage = 274;
        g_panel.history.SelectedIndex(1);
        before = requests.size();
        RequestSelectedAction(L"copy");
        winrt::check_hresult(sent(before, L"copy", L"menu-image") == 1 && !sent(before, L"paste", L"menu-image") ? S_OK : E_FAIL);
        stage = 2741;
        co_await show();
        before = requests.size();
        const auto pasteAction = findCommand(menu, L"Copy and paste");
        const auto pasteGlyph = CardCommandIconHost(pasteAction);
        vpaste::winui::SetGlyphInteraction(pasteGlyph, vpaste::winui::IconInteraction::PointerOver, true);
        winrt::check_hresult(pasteGlyph.Resources().HasKey(winrt::box_value(vpaste::winui::IconScaleResource)) ? S_OK : E_FAIL);
        invoke(pasteAction); co_await NextNativeFrame();
        co_await awaitActionDismissal(menu);
        winrt::check_hresult(sent(before, L"paste", L"menu-text") == 1 && !sent(before, L"copy", L"menu-text") ? S_OK : E_FAIL);
        co_await closeMenu(menu);
        stage = 2742;
        co_await show();
        before = requests.size();
        invoke(findCommand(menu, L"Paste as plain text")); co_await NextNativeFrame();
        co_await awaitActionDismissal(menu);
        winrt::check_hresult(sent(before, L"pastePlain", L"menu-text") == 1 && !sent(before, L"paste", L"menu-text") &&
            !sent(before, L"copyPlain", L"menu-text") ? S_OK : E_FAIL);
        co_await closeMenu(menu);
        stage = 2743;
        co_await show();
        before = requests.size();
        invoke(findCommand(menu, L"Delete record")); co_await NextNativeFrame();
        co_await awaitActionDismissal(menu);
        winrt::check_hresult(sent(before, L"delete", L"menu-text") == 1 && !FindCard(L"menu-text") &&
            g_selectedHash == L"menu-image" && !g_deleteConfirmationOpen && !g_panel.deletionDialog ? S_OK : E_FAIL);
        finishDelete(L"Synthetic delete failure");
        winrt::check_hresult(g_panel.feedback.Message() == L"Synthetic delete failure" ? S_OK : E_FAIL);
        co_await closeMenu(menu);
        reconcileFailedDeletes();
        winrt::check_hresult(FindCard(L"menu-text") && g_selectedHash == L"menu-image" ? S_OK : E_FAIL);
        stage = 275;
        before = requests.size();
        g_panel.history.SelectedIndex(1);
        HandleMainKey({.key=VK_DELETE, .repeated=true});
        winrt::check_hresult(!sent(before, L"delete", L"menu-image") ? S_OK : E_FAIL);
        HandleMainKey({.key=VK_DELETE});
        DeleteCard(L"menu-text");
        winrt::check_hresult(!FindCard(L"menu-image") && !FindCard(L"menu-text") &&
            !sent(before, L"delete", L"menu-text") ? S_OK : E_FAIL);
        finishDelete(L"Synthetic delete failure");
        winrt::check_hresult(sent(before, L"delete", L"menu-text") == 1 ? S_OK : E_FAIL);
        finishDelete(L"Synthetic delete failure");
        DeleteCard(L"missing-row");
        winrt::check_hresult(sent(before, L"delete", L"menu-image") == 1 && !sent(before, L"delete", L"missing-row") &&
            !g_deleteConfirmationOpen ? S_OK : E_FAIL);
        reconcileFailedDeletes();
        SetQueueViewActive(true);
        g_panel.history.SelectedItems().Append(g_panel.history.Items().GetAt(0));
        g_panel.history.SelectedItems().Append(g_panel.history.Items().GetAt(1));
        winrt::check_hresult(g_panel.queueOpen && g_queueViewActive && g_panel.queueAdd.IsEnabled() ? S_OK : E_FAIL);
        before = requests.size();
        DeleteCard(L"menu-text");
        winrt::check_hresult(!sent(before, L"delete", L"menu-text") ? S_OK : E_FAIL);
        invoke(g_panel.queueAdd); co_await NextNativeFrame();
        const auto add = std::find_if(requests.begin() + before, requests.end(), [](auto const &bytes) {
            return JsonObject::Parse(winrt::to_hstring(bytes)).GetNamedString(L"op") == L"queueAdd";
        });
        winrt::check_hresult(add != requests.end() ? S_OK : E_FAIL);
        const auto selected = JsonObject::Parse(winrt::to_hstring(*add)).GetNamedArray(L"hashes");
        winrt::check_hresult(selected.Size() == 2 && selected.GetStringAt(0) == L"menu-text" &&
            selected.GetStringAt(1) == L"menu-image" ? S_OK : E_FAIL);
        SetQueueViewActive(false);
        stage = 2751;
        tagsReply(LR"({"op":"tags","data":{"items":[]}})");
        co_await AwaitNativeLoaded(target);
        co_await show();
        const auto empty = CardMenuBranch(menu, L"Tags");
        expandTags(menu);
        co_await NextNativeFrame();
        const auto create = find(empty.Items(), L"Create and assign tag…").as<MenuFlyoutItem>();
        checkCardIcon(CardCommandIconHost(create), 16, false);
        winrt::check_hresult(!CardCommandIconLayer(create, L"CardIconAccent") ? S_OK : E_FAIL);
        winrt::check_hresult(!find(empty.Items(), L"No tags yet").as<MenuFlyoutItem>().IsEnabled() ? S_OK : E_FAIL);
        co_await AwaitNativeLoaded(create);
        g_searchSubmitRequestId = g_latestQueryId;
        stage = 2752;
        invoke(create);
        for (int frame = 0; frame < 12 && !g_panel.recordTagEditor->IsOpen(); ++frame) co_await NextNativeFrame();
        winrt::check_hresult(!menu.IsOpen() && g_panel.recordTagEditor->IsOpen() && !g_searchSubmitRequestId ? S_OK : E_FAIL);
        co_await AwaitNativeLoaded(g_panel.recordTagEditor->TestRoot());
        before = requests.size();
        g_panel.recordTagEditor->TestName(L"First tag");
        g_panel.recordTagEditor->TestSave();
        winrt::check_hresult(sent(before, L"recordTagCreate", L"") == 1 ? S_OK : E_FAIL);
        const auto created = JsonObject::Parse(winrt::to_hstring(requests.back()));
        auto createdReply = JsonObject::Parse(LR"({"op":"recordTagCreate","data":{"tag":{"id":9,"name":"First tag"}}})");
        createdReply.Insert(L"id", created.GetNamedValue(L"id"));
        ApplyResponse(winrt::to_string(createdReply.Stringify()));
        winrt::check_hresult(sent(before, L"recordTagAssign", L"menu-text") == 1 ? S_OK : E_FAIL);
        const auto assignment = JsonObject::Parse(winrt::to_hstring(requests.back()));
        auto assignedReply = JsonObject::Parse(LR"({"op":"recordTagAssign","data":{}})");
        assignedReply.Insert(L"id", assignment.GetNamedValue(L"id"));
        const auto beforeAssignRefresh = g_latestQueryId;
        stage = 27521;
        ApplyResponse(winrt::to_string(assignedReply.Stringify()));
        winrt::check_hresult(!g_panel.recordTagEditor->IsOpen() && g_latestQueryId > beforeAssignRefresh ? S_OK : E_FAIL);
        const auto assignedRows = JsonObject::Parse(response.Stringify());
        assignedRows.GetNamedObject(L"data").GetNamedArray(L"items").GetObjectAt(0).Insert(
            L"tags", JsonArray::Parse(LR"([{"id":9,"name":"First tag"}])"));
        reply(assignedRows);
        const auto assignedCard = FindCard(L"menu-text");
        winrt::check_hresult(assignedCard && assignedCard->tagChip.Visibility() == Visibility::Visible &&
            assignedCard->tags.Text() == L"First tag" ? S_OK : E_FAIL);
        stage = 2753;
        tagsReply(LR"({"op":"tags","data":{"items":[{"id":9,"name":"Work"}]}})");
        g_panel.customTabs.SelectedItem(DynamicTab(RecordTabId(9)));
        const auto onlyMatch = JsonObject::Parse(LR"({"op":"query","data":{"items":[{"hash":"only-match","itemType":"Text","tags":[{"id":9,"name":"Work"}]}]}})");
        reply(onlyMatch);
        for (bool reject : {true, false}) {
            const CardTarget onlyMatchTarget{L"only-match", 0};
            const auto card = FindCard(onlyMatchTarget);
            winrt::check_hresult(card ? S_OK : E_FAIL);
            const auto sub = CardMenuBranch(EnsureCardContextMenu(*card, onlyMatchTarget.hash), L"Tags");
            PopulateCardTagMenu(sub, onlyMatchTarget, card->tagIds, std::make_shared<bool>(false), [] {});
            const auto toggle = sub.Items().GetAt(0).as<ToggleMenuFlyoutItem>();
            winrt::check_hresult(toggle.IsChecked() && !find(sub.Items(), L"All tags are assigned").as<MenuFlyoutItem>().IsEnabled() &&
                find(sub.Items(), L"Create and assign tag…").as<MenuFlyoutItem>().IsEnabled() &&
                sub.Items().GetAt(sub.Items().Size() - 2).try_as<MenuFlyoutSeparator>() ? S_OK : E_FAIL);
            const auto initial = requests.size();
            toggle.IsChecked(false);
            winrt::check_hresult(sent(initial, L"removeTag", L"only-match") == 1 ? S_OK : E_FAIL);
            const auto previous = g_latestQueryId;
            auto removal = JsonObject::Parse(reject ? LR"({"op":"removeTag","error":"Controlled fixture failure"})"
                                                    : LR"({"op":"removeTag","data":{}})");
            removal.Insert(L"id", requestFor(initial, L"removeTag", L"only-match").GetNamedValue(L"id"));
            ApplyResponse(winrt::to_string(removal.Stringify()));
            winrt::check_hresult(g_latestQueryId > previous && g_historyView.requestedQuery.tag == L"Work" ? S_OK : E_FAIL);
            reply(reject ? onlyMatch : JsonObject::Parse(LR"({"op":"query","data":{"items":[]}})"));
            winrt::check_hresult(PanelVisible() && g_selectedTagId == 9 &&
                (reject ? FindCard(L"only-match") && g_panel.feedback.IsOpen() && g_panel.feedback.Message() == L"Controlled fixture failure"
                        : g_hashes.empty()) ? S_OK : E_FAIL);
        }
        stage = 276;
        co_return;
    }

    stage = 2761;
    SelectBuiltinCategory(0);
    reply(response);
    const auto file = FindCard(L"menu-file");
    g_panel.history.ScrollIntoView(file->frame);
    co_await NextNativeFrame();
    co_await AwaitNativeLoaded(file->surface);
    if (!file->cardRequestId) RequestCardDetails(L"menu-file");
    const auto filePopup = EnsureCardContextMenu(*file, L"menu-file");
    ShowCardContextMenu(filePopup, file->surface);
    co_await NextNativeFrame();
    stage = 27611;
    const auto fileExport = file->menu.exportImage;
    const auto fileDelete = FindCardMenuCommand(filePopup, L"Delete record");
    if (!fileDelete.IsLoaded())
        std::fprintf(stderr, "WinUI file menu after ShowAt: open=%d preview loaded=%d anchor=%.1fx%.1f\n",
            filePopup.IsOpen(), FindCardMenuCommand(filePopup, L"Preview").IsLoaded(),
            file->surface.ActualWidth(), file->surface.ActualHeight());
    co_await AwaitNativeLoaded(fileDelete);
    const auto deletePeer = Automation::Peers::FrameworkElementAutomationPeer::CreatePeerForElement(fileDelete);
    const auto initialBounds = deletePeer.GetBoundingRectangle();
    winrt::check_hresult(filePopup.IsOpen() && initialBounds.Height > 0 && !fileExport.IsEnabled() &&
        fileExport.Visibility() == Visibility::Collapsed ? S_OK : E_FAIL);
    auto details = JsonObject::Parse(LR"({"op":"card","data":{"hash":"menu-file","actions":{"canExportImage":true}}})");
    details.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(file->cardRequestId)));
    ApplyResponse(winrt::to_string(details.Stringify()));
    co_await NextNativeFrame();
    winrt::check_hresult(filePopup.IsOpen() && file->pendingMenuActions &&
        !fileExport.IsEnabled() && fileExport.Visibility() == Visibility::Collapsed &&
        deletePeer.GetBoundingRectangle() == initialBounds ? S_OK : E_FAIL);
    co_await closeMenu(filePopup);
    stage = 27612;
    ShowCardContextMenu(filePopup, file->surface);
    co_await AwaitNativeLoaded(fileExport);
    winrt::check_hresult(!file->pendingMenuActions && fileExport.IsEnabled() ? S_OK : E_FAIL);
    co_await closeMenu(filePopup);

    stage = 2762;
    auto reordered = JsonObject::Parse(response.Stringify());
    const auto reorderedItems = reordered.GetNamedObject(L"data").GetNamedArray(L"items");
    const auto firstItem = reorderedItems.GetAt(0);
    reorderedItems.SetAt(0, reorderedItems.GetAt(1));
    reorderedItems.SetAt(1, firstItem);
    RequestHistory(true); reply(reordered);
    const auto movedCard = FindCard(L"menu-text");
    const auto moved = movedCard->surface;
    const auto movedMenu = EnsureCardContextMenu(*movedCard, L"menu-text");
    g_panel.history.SelectedIndex(0);
    g_panel.history.ScrollIntoView(g_panel.history.Items().GetAt(1));
    co_await AwaitNativeLoaded(moved);
    before = requests.size();
    movedMenu.ShowAt(moved); co_await NextNativeFrame();
    const auto addFavorite = FindCardMenuCommand(movedMenu, L"Add favorite");
    winrt::check_hresult(g_selectedHash == L"menu-text" && sent(before, L"previewSelect", L"menu-text") == 1 && addFavorite ? S_OK : E_FAIL);
    // A newer favorite value must not invert the action the open menu offered.
    g_favorites[1] = true;
    invoke(addFavorite); co_await NextNativeFrame();
    co_await awaitActionDismissal(movedMenu);
    winrt::check_hresult(sent(before, L"favorite", L"menu-text") == 1 &&
        requestFor(before, L"favorite", L"menu-text").GetNamedBoolean(L"favorite") ? S_OK : E_FAIL);
    co_await closeMenu(movedMenu);
    auto replaced = JsonObject::Parse(reordered.Stringify());
    replaced.GetNamedObject(L"data").GetNamedArray(L"items").GetObjectAt(1).Insert(L"id", JsonValue::CreateNumberValue(201));
    RequestHistory(true); reply(replaced);
    winrt::check_hresult(!GuardedCardAction({L"menu-text", 101})(L"paste", L"menu-text", {}) &&
        !GuardedCardAction({L"removed-from-view", 300})(L"copyFolder", L"removed-from-view", {}) ? S_OK : E_FAIL);

    stage = 2763;
    before = requests.size();
    RequestHistory(true);
    DeleteCard(L"menu-image");
    winrt::check_hresult(!sent(before, L"delete", L"menu-image") && !g_panel.deletionDialog ? S_OK : E_FAIL);
    reply(response);

    stage = 2764;
    std::fprintf(stderr, "WinUI card async: queue selection and preview\n");
    SetQueueViewActive(true);
    co_await NextNativeFrame();
    const auto firstContainer = g_panel.history.ContainerFromIndex(0).as<ListViewItem>();
    const auto secondContainer = g_panel.history.ContainerFromIndex(1).as<ListViewItem>();
    vpaste::winui::MainKeyInput enter;
    enter.key = VK_RETURN; enter.area = vpaste::winui::InputArea::History;
    before = requests.size();
    winrt::check_hresult(HandleMainKey(enter, g_panel.history) && g_queueSelectedHashes.empty() ? S_OK : E_FAIL);
    winrt::check_hresult(HandleMainKey(enter, firstContainer) &&
        g_queueSelectedHashes == std::vector<std::wstring>{L"menu-text"} ? S_OK : E_FAIL);
    enter.repeated = true;
    (void)HandleMainKey(enter, secondContainer);
    winrt::check_hresult(g_queueSelectedHashes == std::vector<std::wstring>{L"menu-text"} &&
        !sent(before, L"paste", L"menu-text") && !sent(before, L"paste", L"menu-image") ? S_OK : E_FAIL);
    const auto selectedBeforePreview = g_queueSelectedHashes;
    const auto beforePreviewQuery = CurrentHistoryQuery();
    winrt::check_hresult(OpenSelectedCardMenu(secondContainer) ? S_OK : E_FAIL);
    const auto queuePopup = menuFor(1);
    co_await NextNativeFrame();
    const auto queuePreviewCommand = FindCardMenuCommand(queuePopup, L"Preview");
    co_await AwaitNativeLoaded(queuePreviewCommand);
    for (int frame = 0; frame < 12 && queuePreviewCommand.FocusState() != FocusState::Keyboard; ++frame) co_await NextNativeFrame();
    const auto visibleCommands = [&] {
        const auto items = queuePopup.Items();
        return std::count_if(items.begin(), items.end(), [](MenuFlyoutItemBase const &item) {
            return item.Visibility() == Visibility::Visible;
        });
    };
    winrt::check_hresult(visibleCommands() == 1 && queuePreviewCommand.Visibility() == Visibility::Visible &&
        queuePreviewCommand.FocusState() == FocusState::Keyboard ? S_OK : E_FAIL);
    stage = 27641;
    {
        bool closed = false;
        const auto observer = queuePopup.Closed(winrt::auto_revoke, [&](auto const &, auto const &) { closed = true; });
        invoke(queuePreviewCommand);
        for (int frame = 0; frame < 60 && !closed; ++frame) co_await NextNativeFrame();
        winrt::check_hresult(closed && !queuePopup.IsOpen() ? S_OK : E_FAIL);
    }
    std::fprintf(stderr, "WinUI queue card preview: visible commands=%td requests=%td focus tracked=%d\n",
        visibleCommands(), sent(before, L"previewToggle", L"menu-image"), g_queuePreviewFocus.has_value());
    winrt::check_hresult(CardShortcutGrid(queuePopup).Children().Size() == 4 && visibleCommands() > 1 ? S_OK : E_FAIL);
    stage = 27642;
    winrt::check_hresult(g_queuePreviewFocus && sent(before, L"previewToggle", L"menu-image") == 1 &&
        g_queueSelectedHashes == selectedBeforePreview ? S_OK : E_FAIL);
    const auto previewId = g_queuePreviewFocus->request;
    ApplyResponse(R"({"op":"nativeReaderHide","data":{"generation":700}})");
    ApplyResponse(R"({"op":"nativeReaderBegin","data":{"generation":701}})");
    const auto opened = std::string{R"({"op":"previewToggle","data":null,"id":)"} + std::to_string(previewId) + "}";
    ApplyResponse(opened);
    WindowProc(g_panel.window, kFocusHistory, 0, 0);
    winrt::check_hresult(g_queuePreviewFocus && g_queuePreviewFocus->ready && !g_queuePreviewFocus->closed ? S_OK : E_FAIL);
    stage = 27643;
    const auto navigation = std::string{R"({"op":"previewNavigation","data":{"key":"Tab","direction":1,"ctrlKey":true,"sourceRequest":)"}
        + std::to_string(previewId) + "}}";
    ApplyResponse(navigation);
    ApplyResponse(R"({"op":"nativeReaderHide","data":{"generation":701}})");
    winrt::check_hresult(g_queuePreviewFocus && !g_queuePreviewFocus->closed && CurrentHistoryQuery() == beforePreviewQuery ? S_OK : E_FAIL);
    ApplyResponse(R"({"op":"nativeReaderHide","data":{"generation":702}})");
    WindowProc(g_panel.window, kFocusHistory, 0, kPreviewFocusReturn);
    co_await NextNativeFrame();
    stage = 27644;
    winrt::check_hresult(!g_queuePreviewFocus && g_queueSelectedHashes == selectedBeforePreview &&
        HistoryIndexFromSource(Input::FocusManager::GetFocusedElement(g_panel.root.XamlRoot())) == 1 ? S_OK : E_FAIL);
    ToggleQueueCardPreview(L"menu-image");
    stage = 27645;
    auto previewFailure = std::string{R"({"op":"previewToggle","error":"Controlled preview failure","id":)"}
        + std::to_string(g_queuePreviewFocus->request) + "}";
    ApplyResponse(previewFailure);
    winrt::check_hresult(!g_queuePreviewFocus && g_panel.feedback.Message() == L"Controlled preview failure" ? S_OK : E_FAIL);
    ToggleQueueCardPreview(L"menu-image");
    SetQueueViewActive(false);
    winrt::check_hresult(!g_queuePreviewFocus ? S_OK : E_FAIL);

    stage = 2765;
    ApplyFilters(JsonArray::Parse(LR"([{"id":"filter-fixture","name":"Example filter","filter":{}}])"));
    tagsReply(LR"({"op":"tags","data":{"items":[{"id":9,"name":"Work"}]}})");
    const std::array<std::wstring, 2> tabIds{L"filter-fixture", RecordTabId(9)};
    SetSearchText(L"preserve this query");
    for (const auto &tab : tabIds) {
        const bool tag = tab == tabIds[1];
        g_panel.customTabs.SelectedItem(DynamicTab(tab));
        reply(response);
        g_panel.history.SelectedIndex(0);
        before = requests.size();
        ConfirmDeleteTab(tab);
        auto dialog = g_panel.deletionDialog;
        co_await AwaitNativeLoaded(dialog);
        dialog.Hide();
        while (g_deleteConfirmationOpen) co_await NextNativeFrame();
        const auto op = tag ? L"recordTagDelete" : L"filtersDelete";
        winrt::check_hresult(!sent(before, op, L"") && !sent(before, L"previewDismiss", L"") &&
            DynamicTab(tab) && g_panel.customTabs.SelectedItem() == DynamicTab(tab) ? S_OK : E_FAIL);
        ConfirmDeleteTab(tab);
        dialog = g_panel.deletionDialog;
        co_await AwaitNativeLoaded(dialog);
        invoke(primaryButton(primaryButton, dialog));
        while (g_deleteConfirmationOpen) co_await NextNativeFrame();
        winrt::check_hresult(sent(before, op, L"") == 1 && !sent(before, L"delete", L"menu-text") ? S_OK : E_FAIL);
        auto deletionReply = requestFor(before, op, L"");
        deletionReply.Insert(L"data", JsonObject{});
        ApplyResponse(winrt::to_string(deletionReply.Stringify()));
        if (tag) {
            tagsReply(LR"({"op":"tags","data":{"items":[]}})");
        } else {
            auto filters = JsonObject::Parse(LR"({"op":"filtersList","data":{"items":[]}})");
            filters.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(g_latestFiltersRequestId)));
            ApplyResponse(winrt::to_string(filters.Stringify()));
        }
        winrt::check_hresult(!DynamicTab(tab) && FilterIndex() == 0 && g_selectedFilterId.empty() &&
            !g_selectedTagId && SearchText() == L"preserve this query" ? S_OK : E_FAIL);
        before = requests.size();
        reply(response);
        winrt::check_hresult(g_selectedHash == L"menu-text" && !sent(before, L"previewDismiss", L"") &&
            !sent(before, L"previewSelect", L"menu-text") ? S_OK : E_FAIL);
    }

    stage = 2766;
    ApplyFilters(JsonArray::Parse(LR"([{"id":"drag-first","name":"First"},{"id":"drag-last","name":"Last"}])"));
    co_await NextNativeFrame();
    before = requests.size();
    BeginTabDropPreview(L"drag-first");
    winrt::check_hresult(g_tabDrop.bounds.size() == 2 ? S_OK : E_FAIL);
    const auto lastTab = g_tabDrop.bounds.back();
    winrt::check_hresult(PreviewTabDrop(L"drag-first", lastTab.X + lastTab.Width) && g_tabDrop.target == L"drag-last" ? S_OK : E_FAIL);
    ClearTabDropPreview();
    winrt::check_hresult(g_tabDrop.target.empty() && g_panel.tabDropMarker.Visibility() == Visibility::Collapsed &&
        !sent(before, L"tabOrderSave", L"") && g_dynamicIds.front() == L"drag-first" ? S_OK : E_FAIL);
    SaveTabDrop(L"drag-first", L"drag-last");
    const auto move = requestFor(before, L"tabOrderSave", L"");
    winrt::check_hresult(move.GetNamedString(L"sourceId") == L"drag-first" && move.GetNamedString(L"targetId") == L"drag-last" &&
        !move.GetNamedBoolean(L"before") ? S_OK : E_FAIL);
    ApplyResponse(R"({"op":"tabOrderChanged","data":{"order":["drag-last","drag-first"]}})");
    winrt::check_hresult(g_dynamicIds == std::vector<std::wstring>{L"drag-last", L"drag-first"} ? S_OK : E_FAIL);
    stage = 2767;
}

winrt::Windows::Foundation::IAsyncAction CheckNativeTray(
    const std::vector<std::string> &requests, std::uint32_t &stage) {
    using namespace winrt::Microsoft::UI::Xaml;
    using namespace winrt::Microsoft::UI::Xaml::Controls;
    using namespace winrt::Windows::Data::Json;
    const auto require = [](bool condition) { winrt::check_hresult(condition ? S_OK : E_FAIL); };
    const vpaste::winui::LanguageScope language;
    vpaste::winui::UseLanguage(false);
    // 足高保锚夹具：屏幕 640x600、锚顶 480，展开 403px 定时暂停菜单仍可严格贴紧锚底 478。
    const std::string show = R"({"op":"nativeTrayShow","data":{"anchor":[378,480,402,504],
        "workArea":[0,0,640,540],"monitorArea":[0,0,640,600],"dpiScale":1,
        "paused":false,"theme":"light","textScale":1,"updateReady":false}})";
    stage = 27801;
    require(!g_panel.trayWindow && !IsWindowVisible(g_panel.window));
    ApplyResponse(show);
    require(g_panel.trayWindow && !IsWindowVisible(g_panel.window));
    co_await vpaste::winui::TestTrayWindow(*g_panel.trayWindow, stage);
    vpaste::winui::UseLanguage(false);
    stage = 27808;
    auto &tray = *g_panel.trayWindow;
    const auto popup = tray.Handle();
    ApplyResponse(show);
    auto list = tray.TestRoot().as<Grid>().Children().GetAt(0).as<Viewbox>().Child().as<StackPanel>().Children();
    const auto invoke = [&](std::uint32_t index) {
        Automation::Peers::FrameworkElementAutomationPeer::CreatePeerForElement(list.GetAt(index).as<Button>())
            .GetPattern(Automation::Peers::PatternInterface::Invoke).as<Automation::Provider::IInvokeProvider>().Invoke();
    };
    const auto checkRequest = [&](std::size_t sizeBefore, const wchar_t *name) {
        require(requests.size() == sizeBefore + 1);
        const auto event = JsonObject::Parse(winrt::to_hstring(requests.back()));
        require(event.GetNamedString(L"op") == L"nativeTrayAction" && event.GetNamedString(L"argument") == name);
        return static_cast<std::uint64_t>(event.GetNamedNumber(L"id"));
    };
    auto before = requests.size();
    invoke(0);
    co_await NextNativeFrame();
    const auto pause = checkRequest(before, L"pause");
    require(IsWindowVisible(popup) && list.GetAt(0).as<Button>().Opacity() < 1);
    before = requests.size();
    ApplyResponse(show);
    invoke(0);
    co_await NextNativeFrame();
    require(requests.size() == before && IsWindowVisible(popup));
    ApplyResponse(R"({"op":"nativeTrayState","data":{"paused":true,"theme":"light","textScale":1,"updateReady":false}})");
    const auto finish = [](std::uint64_t id, bool ok) {
        ApplyResponse("{\"op\":\"nativeTrayAction\",\"id\":" + std::to_string(id) +
            (ok ? ",\"data\":{}}" : ",\"error\":\"fixture\"}"));
    };
    finish(pause, true);
    require(IsWindowVisible(popup) && list.GetAt(0).as<Button>().Opacity() == 1 &&
        Automation::AutomationProperties::GetName(list.GetAt(0)) == L"剪贴板记录, 已暂停监听剪贴板");
    stage = 27809;
    // 方案 A 托盘顺序：0=Status, 1=TimedRow(含右侧 ComboBox), 2=Main, 3=Settings, 4=Separator, 5=UpdateRow, 6=Quit。
    const auto timedRow = list.GetAt(1).as<Grid>();
    const auto timedSelect = timedRow.Children().GetAt(2).as<ComboBox>();
    require(timedSelect != nullptr && timedSelect.SelectedIndex() == -1 && timedSelect.Items().Size() == 5);
    // 依次验证 5/15/30/60 分钟与手动恢复 5 个下拉选项：选中即重置占位、发送对应动作，成功后自动收起托盘。
    const std::array<std::pair<const wchar_t *, int>, 5> expectedTimedChoices{{
        {L"pauseFor", 5},
        {L"pauseFor", 15},
        {L"pauseFor", 30},
        {L"pauseFor", 60},
        {L"pauseUntilResumed", 0},
    }};
    for (int idx = 0; idx < static_cast<int>(expectedTimedChoices.size()); ++idx) {
        if (!IsWindowVisible(popup)) {
            ApplyResponse(show);
            co_await NextNativeFrame();
        }
        before = requests.size();
        timedSelect.SelectedIndex(idx);
        co_await NextNativeFrame();
        const auto &[expectedArg, expectedMinutes] = expectedTimedChoices[static_cast<std::size_t>(idx)];
        const auto timedReq = checkRequest(before, expectedArg);
        const auto chosen = JsonObject::Parse(winrt::to_hstring(requests.back()));
        // idx=0 承接上一步 paused=true 状态；后续 idx>0 由 show(paused=false) 重新打开。
        // pauseUntilResumed 不携带 minutes 键，pauseFor 携带对应分钟数。
        const bool minutesMatch = expectedMinutes > 0
            ? (chosen.HasKey(L"minutes") && chosen.GetNamedNumber(L"minutes") == expectedMinutes)
            : !chosen.HasKey(L"minutes");
        require(timedSelect.SelectedIndex() == -1 &&
            minutesMatch &&
            chosen.GetNamedBoolean(L"paused") == (idx == 0));
        // 上一次暂停变更尚未返回时，状态开关不会再发出第二个请求。
        before = requests.size(); invoke(0); co_await NextNativeFrame();
        require(requests.size() == before);
        finish(timedReq, true);
        require(!IsWindowVisible(popup));
    }
    stage = 278091;
    // 真实键盘输入全链路验证：聚焦 ComboBox -> Space 展开 -> 模拟 WA_INACTIVE 不误关托盘 -> Down + Enter 选定 15 分钟并关闭。
    {
        ApplyResponse(show);
        co_await NextNativeFrame();
        HWND trayInputSite = nullptr;
        EnumChildWindows(popup, [](HWND child, LPARAM result) -> BOOL {
            wchar_t kind[64]{};
            if (!GetClassNameW(child, kind, 64) || std::wstring_view{kind} != L"InputSiteWindowClass") return TRUE;
            *reinterpret_cast<HWND *>(result) = child;
            return FALSE;
        }, reinterpret_cast<LPARAM>(&trayInputSite));
        require(trayInputSite != nullptr && GetWindowThreadProcessId(trayInputSite, nullptr) == GetCurrentThreadId());
        const auto activeKeyTarget = [&]() -> HWND {
            HWND target = trayInputSite;
            EnumThreadWindows(GetCurrentThreadId(), [](HWND hwnd, LPARAM param) -> BOOL {
                if (!IsWindowVisible(hwnd)) return TRUE;
                wchar_t cls[96]{};
                const auto len = GetClassNameW(hwnd, cls, static_cast<int>(std::size(cls)));
                if (len > 0 && std::wstring_view{cls, static_cast<std::size_t>(len)} == vpaste::winui::kPopupWindowSiteBridgeClass &&
                    vpaste::winui::ClassifyPopupOwnership(hwnd) == vpaste::winui::PopupOwnership::NonContent) {
                    HWND popupInput = nullptr;
                    EnumChildWindows(hwnd, [](HWND child, LPARAM res) -> BOOL {
                        wchar_t kind[64]{};
                        if (!GetClassNameW(child, kind, 64) || std::wstring_view{kind} != L"InputSiteWindowClass") return TRUE;
                        *reinterpret_cast<HWND *>(res) = child;
                        return FALSE;
                    }, reinterpret_cast<LPARAM>(&popupInput));
                    if (popupInput) {
                        *reinterpret_cast<HWND *>(param) = popupInput;
                        return FALSE;
                    }
                }
                return TRUE;
            }, reinterpret_cast<LPARAM>(&target));
            return target;
        };
        const auto sendTrayKey = [&](UINT key) -> winrt::Windows::Foundation::IAsyncAction {
            const HWND target = activeKeyTarget();
            const bool extended = key == VK_DOWN || key == VK_UP || key == VK_HOME || key == VK_END;
            const auto bits = 1u | (MapVirtualKeyW(key, MAPVK_VK_TO_VSC) << 16) | (extended ? (1u << 24) : 0u);
            winrt::check_bool(PostMessageW(target, WM_KEYDOWN, key, static_cast<LPARAM>(bits)));
            co_await NextNativeFrame();
            winrt::check_bool(PostMessageW(target, WM_KEYUP, key, static_cast<LPARAM>(bits | (3u << 30))));
            co_await NextNativeFrame();
        };
        require(timedSelect.Focus(FocusState::Keyboard));
        co_await NextNativeFrame();
        co_await sendTrayKey(VK_SPACE);
        for (int frame = 0; frame < 15 && !timedSelect.IsDropDownOpen(); ++frame) co_await NextNativeFrame();
        stage = 278092;
        require(timedSelect.IsDropDownOpen());
        // 验证下拉展开期间：激活切至自有 PopupWindowSiteBridge 不误关托盘，而切至明确的非自有外部窗口（g_panel.window）立即关闭下拉并收起托盘。
        HWND ownedPopupHwnd = nullptr;
        EnumThreadWindows(GetCurrentThreadId(), [](HWND hwnd, LPARAM param) -> BOOL {
            if (!IsWindowVisible(hwnd)) return TRUE;
            wchar_t cls[96]{};
            const auto len = GetClassNameW(hwnd, cls, static_cast<int>(std::size(cls)));
            if (len > 0 && std::wstring_view{cls, static_cast<std::size_t>(len)} == vpaste::winui::kPopupWindowSiteBridgeClass &&
                vpaste::winui::ClassifyPopupOwnership(hwnd) == vpaste::winui::PopupOwnership::NonContent) {
                *reinterpret_cast<HWND *>(param) = hwnd;
                return FALSE;
            }
            return TRUE;
        }, reinterpret_cast<LPARAM>(&ownedPopupHwnd));
        require(ownedPopupHwnd != nullptr);
        SendMessageW(popup, WM_ACTIVATE, WA_INACTIVE, reinterpret_cast<LPARAM>(ownedPopupHwnd));
        require(IsWindowVisible(popup) && timedSelect.IsDropDownOpen());
        SendMessageW(popup, WM_ACTIVATE, WA_INACTIVE, 0);
        require(IsWindowVisible(popup) && timedSelect.IsDropDownOpen());
        // 收到非自有外部窗口激活时，必须同步关闭下拉并收起托盘窗。
        SendMessageW(popup, WM_ACTIVATE, WA_INACTIVE, reinterpret_cast<LPARAM>(g_panel.window));
        co_await NextNativeFrame();
        require(!IsWindowVisible(popup) && !timedSelect.IsDropDownOpen());
        // 重新打开托盘并走完 Space -> Down -> Return 键盘选定 15 分钟全链路。
        ApplyResponse(show);
        co_await NextNativeFrame();
        require(timedSelect.Focus(FocusState::Keyboard));
        co_await NextNativeFrame();
        co_await sendTrayKey(VK_SPACE);
        for (int frame = 0; frame < 15 && !timedSelect.IsDropDownOpen(); ++frame) co_await NextNativeFrame();
        require(timedSelect.IsDropDownOpen());
        // Space 展开下拉框后默认焦点位于第 0 项（5 分钟），按 1 次 Down 移至第 1 项（15 分钟）后 Enter 确认。
        stage = 278093;
        before = requests.size();
        co_await sendTrayKey(VK_DOWN);
        co_await sendTrayKey(VK_RETURN);
        for (int frame = 0; frame < 15 && requests.size() == before; ++frame) co_await NextNativeFrame();
        stage = 278094;
        const auto kbReq = checkRequest(before, L"pauseFor");
        const auto kbChosen = JsonObject::Parse(winrt::to_hstring(requests.back()));
        std::fprintf(stderr, "WinUI tray ComboBox keyboard result: minutes=%.0f selected=%d\n",
            kbChosen.GetNamedNumber(L"minutes"), timedSelect.SelectedIndex());
        require(kbChosen.GetNamedNumber(L"minutes") == 15 && timedSelect.SelectedIndex() == -1);
        finish(kbReq, true);
        require(!IsWindowVisible(popup));
        std::fprintf(stderr, "WinUI tray ComboBox keyboard + WA_INACTIVE guard passed: minutes=15\n");
    }
    ApplyResponse(show);
    co_await NextNativeFrame();
    before = requests.size(); invoke(3); co_await NextNativeFrame();
    const auto settings = checkRequest(before, L"settings");
    const auto position = JsonObject::Parse(winrt::to_hstring(requests.back()));
    RECT bounds{};
    require(GetWindowRect(popup, &bounds) &&
        position.GetNamedNumber(L"x") == (bounds.left + bounds.right) / 2 &&
        position.GetNamedNumber(L"y") == (bounds.top + bounds.bottom) / 2);
    finish(settings, false);
    require(IsWindowVisible(popup));
    before = requests.size(); invoke(2); co_await NextNativeFrame();
    finish(checkRequest(before, L"showMain"), true);
    require(!IsWindowVisible(popup));
    stage = 27810;
    ApplyResponse(show);
    SendMessageW(popup, WM_KEYDOWN, VK_ESCAPE, 0);
    require(!IsWindowVisible(popup));
    ApplyResponse(show);
    // The opening callback can belong to the shell, not the dock window.
    SendMessageW(popup, WM_ACTIVATE, WA_INACTIVE, 0);
    require(!IsWindowVisible(popup) && !IsWindowVisible(g_panel.window) && tray.Handle() == popup);
    // 硬断言防截屏生效且托盘窗及托盘展开的 ComboBox 下拉框均严格保持 WDA_NONE（红线 3）。
    const bool savedCaptureHidden = vpaste::winui::g_captureHidden;
    DWORD captureError = 0;
    const bool captureApplied = vpaste::winui::SetCaptureHidden(true, &captureError);
    DWORD panelAffinity = 0, trayAffinity = 0;
    const BOOL gotPanelAffinity = GetWindowDisplayAffinity(g_panel.window, &panelAffinity);
    const BOOL gotTrayAffinity = GetWindowDisplayAffinity(popup, &trayAffinity);
    if (!captureApplied || captureError != 0 || !gotPanelAffinity || !gotTrayAffinity ||
        panelAffinity == vpaste::winui::kWdaNone || trayAffinity != vpaste::winui::kWdaNone) {
        std::fprintf(stderr,
            "WinUI tray capture check failed: applied=%d err=%lu gotPanel=%d panelAff=0x%lx gotTray=%d trayAff=0x%lx\n",
            captureApplied ? 1 : 0, static_cast<unsigned long>(captureError),
            gotPanelAffinity ? 1 : 0, static_cast<unsigned long>(panelAffinity),
            gotTrayAffinity ? 1 : 0, static_cast<unsigned long>(trayAffinity));
    }
    require(captureApplied && captureError == 0 &&
        gotPanelAffinity && gotTrayAffinity &&
        panelAffinity != vpaste::winui::kWdaNone &&
        trayAffinity == vpaste::winui::kWdaNone);
    // 开启防截屏时打开托盘 ComboBox 下拉弹窗，并再主动同步一次全线程防截屏状态，验证归属托盘的 PopupWindowSiteBridge 严格保持 WDA_NONE。
    ApplyResponse(show);
    co_await NextNativeFrame();
    timedSelect.IsDropDownOpen(true);
    co_await NextNativeFrame();
    co_await NextNativeFrame();
    (void)vpaste::winui::ApplyCapturePrivacyToOpenWindows();
    co_await NextNativeFrame();
    int trayOwnedPopups = 0;
    bool trayPopupProtected = false;
    struct TrayPopupCheck {
        int *count;
        bool *protectedFlag;
    } trayPopupCheck{&trayOwnedPopups, &trayPopupProtected};
    EnumThreadWindows(GetCurrentThreadId(), [](HWND hwnd, LPARAM param) -> BOOL {
        auto *check = reinterpret_cast<TrayPopupCheck *>(param);
        wchar_t cls[96]{};
        const auto len = GetClassNameW(hwnd, cls, static_cast<int>(std::size(cls)));
        if (len > 0 && std::wstring_view{cls, static_cast<std::size_t>(len)} == vpaste::winui::kPopupWindowSiteBridgeClass &&
            vpaste::winui::ClassifyPopupOwnership(hwnd) == vpaste::winui::PopupOwnership::NonContent) {
            ++(*check->count);
            DWORD affinity = 0;
            if (GetWindowDisplayAffinity(hwnd, &affinity) != FALSE && affinity != vpaste::winui::kWdaNone) {
                *check->protectedFlag = true;
            }
        }
        return TRUE;
    }, reinterpret_cast<LPARAM>(&trayPopupCheck));
    std::fprintf(stderr,
        "WinUI tray dropdown capture privacy check: trayOwnedPopups=%d trayPopupProtected=%d trayAff=0x%lx\n",
        trayOwnedPopups, trayPopupProtected ? 1 : 0, static_cast<unsigned long>(trayAffinity));
    require(!trayPopupProtected &&
        GetWindowDisplayAffinity(popup, &trayAffinity) && trayAffinity == vpaste::winui::kWdaNone);
    timedSelect.IsDropDownOpen(false);
    SendMessageW(popup, WM_CLOSE, 0, 0);
    co_await NextNativeFrame();
    stage = 27811;
    // 验证归属主面板的独立 XAML 浮层（高度 440 DIP 突破 302 DIP 停靠栏边界，强制 WinUI 3 展示独立顶层
    // PopupWindowSiteBridge）在 BindContentFlyoutPrivacy 下自动获得非 WDA_NONE 亲和性，
    // 绝不误伤托盘窗，且关闭防截屏开关时同步实时撤销至 WDA_NONE。
    SetVisible(true, true, false);
    for (int frame = 0; frame < 60 && !IsWindowVisible(g_panel.window); ++frame) {
        co_await NextNativeFrame();
    }
    require(IsWindowVisible(g_panel.window) != FALSE);
    co_await AwaitNativeLoaded(g_panel.addTag);
    Flyout overflowFlyout;
    overflowFlyout.ShouldConstrainToRootBounds(false);
    overflowFlyout.Placement(Controls::Primitives::FlyoutPlacementMode::Bottom);
    Border overflowBody;
    overflowBody.Width(260);
    overflowBody.Height(440);
    overflowFlyout.Content(overflowBody);
    vpaste::winui::BindContentFlyoutPrivacy(overflowFlyout);
    overflowFlyout.ShowAt(g_panel.addTag);
    co_await NextNativeFrame();
    co_await AwaitNativeLoaded(overflowBody);
    co_await NextNativeFrame();
    co_await NextNativeFrame();
    require(overflowFlyout.IsOpen());
    bool foundProtectedPopup = false;
    bool foundUnprotectedOwnedPopup = false;
    bool foundVisibleProtectedPopup = false;
    bool foundVisibleUnprotectedPopup = false;
    int ownedPopupCount = 0;
    int visiblePopupCount = 0;
    DWORD protectedPopupAffinity = 0;
    struct PopupCheck {
        bool *foundProtected;
        bool *foundUnprotected;
        bool *foundVisibleProtected;
        bool *foundVisibleUnprotected;
        int *ownedCount;
        int *visibleCount;
        DWORD *protectedAffinity;
    } popupCheck{&foundProtectedPopup, &foundUnprotectedOwnedPopup,
        &foundVisibleProtectedPopup, &foundVisibleUnprotectedPopup,
        &ownedPopupCount, &visiblePopupCount, &protectedPopupAffinity};
    const auto scanPopups = [&]() {
        foundProtectedPopup = false;
        foundUnprotectedOwnedPopup = false;
        foundVisibleProtectedPopup = false;
        foundVisibleUnprotectedPopup = false;
        ownedPopupCount = 0;
        visiblePopupCount = 0;
        protectedPopupAffinity = 0;
        EnumThreadWindows(GetCurrentThreadId(), [](HWND hwnd, LPARAM param) -> BOOL {
            auto *check = reinterpret_cast<PopupCheck *>(param);
            wchar_t cls[96]{};
            const auto len = GetClassNameW(hwnd, cls, static_cast<int>(std::size(cls)));
            if (len > 0 && std::wstring_view{cls, static_cast<std::size_t>(len)} == vpaste::winui::kPopupWindowSiteBridgeClass) {
                const auto ownership = vpaste::winui::ClassifyPopupOwnership(hwnd);
                if (ownership == vpaste::winui::PopupOwnership::ClipboardContent) {
                    ++(*check->ownedCount);
                    const bool isVisible = IsWindowVisible(hwnd) != FALSE;
                    if (isVisible) ++(*check->visibleCount);
                    DWORD affinity = 0;
                    const BOOL got = GetWindowDisplayAffinity(hwnd, &affinity);
                    if (got != FALSE && affinity != vpaste::winui::kWdaNone) {
                        *check->foundProtected = true;
                        if (isVisible) {
                            *check->foundVisibleProtected = true;
                            *check->protectedAffinity = affinity;
                        } else if (*check->protectedAffinity == 0) {
                            *check->protectedAffinity = affinity;
                        }
                    } else {
                        *check->foundUnprotected = true;
                        if (isVisible) *check->foundVisibleUnprotected = true;
                    }
                }
            }
            return TRUE;
        }, reinterpret_cast<LPARAM>(&popupCheck));
    };
    scanPopups();
    const BOOL gotTrayAfterFlyout = GetWindowDisplayAffinity(popup, &trayAffinity);
    std::fprintf(stderr,
        "WinUI flyout capture check (hidden=1): isOpen=%d ownedPopups=%d visiblePopups=%d visibleProtected=%d visibleUnprotected=%d popupAff=0x%lx panelAff=0x%lx trayAff=0x%lx\n",
        overflowFlyout.IsOpen() ? 1 : 0,
        ownedPopupCount, visiblePopupCount,
        foundVisibleProtectedPopup ? 1 : 0, foundVisibleUnprotectedPopup ? 1 : 0,
        static_cast<unsigned long>(protectedPopupAffinity),
        static_cast<unsigned long>(panelAffinity),
        static_cast<unsigned long>(trayAffinity));
    require(ownedPopupCount >= 1 && visiblePopupCount >= 1 &&
        foundVisibleProtectedPopup && !foundVisibleUnprotectedPopup &&
        gotTrayAfterFlyout && trayAffinity == vpaste::winui::kWdaNone);
    // 浮层保持打开时关闭防截屏开关，验证主面板与独立浮层同步撤销至 WDA_NONE。
    require(vpaste::winui::SetCaptureHidden(false, &captureError) && captureError == 0 &&
        GetWindowDisplayAffinity(g_panel.window, &panelAffinity) &&
        panelAffinity == vpaste::winui::kWdaNone &&
        GetWindowDisplayAffinity(popup, &trayAffinity) &&
        trayAffinity == vpaste::winui::kWdaNone);
    scanPopups();
    std::fprintf(stderr,
        "WinUI flyout capture check (hidden=0): ownedPopups=%d visiblePopups=%d protected=%d visibleUnprotected=%d panelAff=0x%lx trayAff=0x%lx\n",
        ownedPopupCount, visiblePopupCount, foundProtectedPopup ? 1 : 0,
        foundVisibleUnprotectedPopup ? 1 : 0,
        static_cast<unsigned long>(panelAffinity),
        static_cast<unsigned long>(trayAffinity));
    require(ownedPopupCount >= 1 && !foundProtectedPopup && foundVisibleUnprotectedPopup);
    overflowFlyout.Hide();
    co_await NextNativeFrame();
    // 兜底验证 SetWinEventHook(EVENT_OBJECT_SHOW)：即使是一个完全未调用 BindContentFlyoutPrivacy
    // 的独立内容浮层（模拟二级子菜单/动态控件），弹出时也自动获 0x11，且托盘保持 WDA_NONE，关开关后同步还原。
    require(vpaste::winui::IsPopupPrivacyEventHookInstalled());
    require(vpaste::winui::SetCaptureHidden(true, &captureError) && captureError == 0);
    // 先把复用池中已存在的隐藏 PopupWindowSiteBridge 显式还原为 WDA_NONE，确保下方可见浮层的 0x11
    // 100% 由 EVENT_OBJECT_SHOW 钩子在显示瞬间实时施加，而非继承前一次 SetCaptureHidden(true) 残留状态。
    EnumThreadWindows(GetCurrentThreadId(), [](HWND hwnd, LPARAM) -> BOOL {
        wchar_t cls[96]{};
        const auto len = GetClassNameW(hwnd, cls, static_cast<int>(std::size(cls)));
        if (len > 0 && std::wstring_view{cls, static_cast<std::size_t>(len)} == vpaste::winui::kPopupWindowSiteBridgeClass) {
            (void)SetWindowDisplayAffinity(hwnd, vpaste::winui::kWdaNone);
        }
        return TRUE;
    }, 0);
    Flyout unhookedFlyout;
    unhookedFlyout.ShouldConstrainToRootBounds(false);
    unhookedFlyout.Placement(Controls::Primitives::FlyoutPlacementMode::Bottom);
    Border unhookedBody;
    unhookedBody.Width(240);
    unhookedBody.Height(440);
    unhookedFlyout.Content(unhookedBody);
    // 故意不调用 BindContentFlyoutPrivacy，专测 EVENT_OBJECT_SHOW 钩子自动拦截。
    unhookedFlyout.ShowAt(g_panel.addTag);
    co_await NextNativeFrame();
    co_await AwaitNativeLoaded(unhookedBody);
    co_await NextNativeFrame();
    co_await NextNativeFrame();
    require(unhookedFlyout.IsOpen());
    scanPopups();
    const BOOL gotTrayAfterUnhooked = GetWindowDisplayAffinity(popup, &trayAffinity);
    std::fprintf(stderr,
        "WinUI unhooked flyout EVENT_OBJECT_SHOW check (hidden=1): isOpen=%d ownedPopups=%d visiblePopups=%d visibleProtected=%d visibleUnprotected=%d popupAff=0x%lx trayAff=0x%lx\n",
        unhookedFlyout.IsOpen() ? 1 : 0,
        ownedPopupCount, visiblePopupCount,
        foundVisibleProtectedPopup ? 1 : 0, foundVisibleUnprotectedPopup ? 1 : 0,
        static_cast<unsigned long>(protectedPopupAffinity),
        static_cast<unsigned long>(trayAffinity));
    require(ownedPopupCount >= 1 && visiblePopupCount >= 1 &&
        foundVisibleProtectedPopup && !foundVisibleUnprotectedPopup &&
        gotTrayAfterUnhooked && trayAffinity == vpaste::winui::kWdaNone);
    require(vpaste::winui::SetCaptureHidden(false, &captureError) && captureError == 0 &&
        GetWindowDisplayAffinity(g_panel.window, &panelAffinity) &&
        panelAffinity == vpaste::winui::kWdaNone &&
        GetWindowDisplayAffinity(popup, &trayAffinity) &&
        trayAffinity == vpaste::winui::kWdaNone);
    scanPopups();
    std::fprintf(stderr,
        "WinUI unhooked flyout EVENT_OBJECT_SHOW check (hidden=0): ownedPopups=%d visiblePopups=%d protected=%d visibleUnprotected=%d panelAff=0x%lx trayAff=0x%lx\n",
        ownedPopupCount, visiblePopupCount, foundProtectedPopup ? 1 : 0,
        foundVisibleUnprotectedPopup ? 1 : 0,
        static_cast<unsigned long>(panelAffinity),
        static_cast<unsigned long>(trayAffinity));
    require(ownedPopupCount >= 1 && !foundProtectedPopup && foundVisibleUnprotectedPopup);
    unhookedFlyout.Hide();
    co_await NextNativeFrame();
    SetVisible(false, true, false);
    (void)vpaste::winui::SetCaptureHidden(savedCaptureHidden);
    g_panel.trayWindow.reset();
}

winrt::Windows::Foundation::IAsyncAction CheckMenuOpeningFocus(std::uint32_t &stage) {
    using namespace winrt::Microsoft::UI::Xaml;
    using namespace winrt::Microsoft::UI::Xaml::Controls;
    using namespace winrt::Windows::Data::Json;
    stage = 27900;
    SetVisible(true, true, false);
    g_tagIds = {7}; g_tagNames = {L"Focus fixture"}; RebuildTagFilter();
    ApplyFilters(JsonArray::Parse(LR"([{"id":"focus-fixture","name":"Focus filter","filter":{}}])"));
    auto response = JsonObject::Parse(LR"({"op":"query","data":{"items":[{"hash":"focus-record","itemType":"Text","previewText":"Synthetic"}],"hasMore":false}})");
    response.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(g_latestHistoryRequestId)));
    ApplyResponse(winrt::to_string(response.Stringify()));
    winrt::check_hresult(g_panel.rows.size() == 1 ? S_OK : E_FAIL);
    const auto invisible = [](Media::Brush const &brush) {
        const auto solid = brush.try_as<Media::SolidColorBrush>();
        return solid && solid.Color().A == 0;
    };
    const auto postKey = [](UINT key) {
        // Post only to the test panel's own input site, never to the desktop.
        HWND target = GetFocus();
        if (!target) EnumChildWindows(g_panel.window, [](HWND child, LPARAM result) -> BOOL {
            wchar_t kind[64]{};
            if (!GetClassNameW(child, kind, 64) || std::wstring_view{kind} != L"InputSiteWindowClass") return TRUE;
            *reinterpret_cast<HWND *>(result) = child;
            return FALSE;
        }, reinterpret_cast<LPARAM>(&target));
        winrt::check_hresult(target && GetWindowThreadProcessId(target, nullptr) == GetCurrentThreadId() ? S_OK : E_FAIL);
        const auto bits = 1 | (MapVirtualKeyW(key, MAPVK_VK_TO_VSC) << 16) | (key == VK_DOWN ? (1u << 24) : 0);
        winrt::check_bool(PostMessageW(target, WM_KEYDOWN, key, bits));
        winrt::check_bool(PostMessageW(target, WM_KEYUP, key, bits | (3u << 30)));
    };
    const std::array<FrameworkElement, 4> origins{g_panel.addTag, g_panel.rows[0].surface,
        DynamicTab(L"focus-fixture"), DynamicTab(L"record:7")};
    for (const auto &origin : origins) {
        ++stage;
        co_await AwaitNativeLoaded(origin);
        const bool add = origin == g_panel.addTag;
        const bool card = origin == g_panel.rows[0].surface;
        const auto menu = (add ? g_panel.addTag.Flyout()
            : card
                ? Controls::Primitives::FlyoutBase{EnsureCardContextMenu(g_panel.rows[0], g_hashes[0])}
                : Controls::Primitives::FlyoutBase{DynamicTabMenu(origin.as<SelectorBarItem>())});
        if (!add) {
            winrt::check_hresult(!origin.ContextFlyout() ? S_OK : E_FAIL);
            if (card) {
                winrt::check_hresult(!menu.ShouldConstrainToRootBounds() &&
                    menu.Placement() == Controls::Primitives::FlyoutPlacementMode::TopEdgeAlignedLeft ? S_OK : E_FAIL);
            } else {
                winrt::check_hresult(menu.ShouldConstrainToRootBounds() &&
                    menu.Placement() == Controls::Primitives::FlyoutPlacementMode::BottomEdgeAlignedLeft ? S_OK : E_FAIL);
            }
        }
        const auto first = menu.as<MenuFlyout>().Items().GetAt(0).as<Control>();
        if (add) {
            Automation::Peers::FrameworkElementAutomationPeer::CreatePeerForElement(origin)
                .GetPattern(Automation::Peers::PatternInterface::Invoke)
                .as<Automation::Provider::IInvokeProvider>().Invoke();
        } else if (card) {
            ShowCardContextMenu(menu.as<MenuFlyout>(), origin, winrt::Windows::Foundation::Point{8, 8});
        } else {
            menu.as<MenuFlyout>().ShowAt(origin, {8, 8});
        }
        co_await NextNativeFrame();
        co_await AwaitNativeLoaded(first);
        const bool hidden = invisible(first.FocusVisualPrimaryBrush()) && invisible(first.FocusVisualSecondaryBrush());
        std::fprintf(stderr, "WinUI command focus: stage=%u open=%d focus=%d hidden=%d\n", stage, menu.IsOpen(),
            static_cast<int>(first.FocusState()), hidden);
        winrt::check_hresult(menu.IsOpen() && first.UseSystemFocusVisuals() && hidden ? S_OK : E_FAIL);
        if (add) {
            // Deliberately request late keyboard focus once the real popup is
            // loaded. The visual stays hidden until a real navigation event.
            winrt::check_hresult(first.Focus(FocusState::Keyboard) ? S_OK : E_FAIL);
            co_await NextNativeFrame();
            winrt::check_hresult(first.FocusState() == FocusState::Keyboard &&
                invisible(first.FocusVisualPrimaryBrush()) ? S_OK : E_FAIL);
            postKey(VK_DOWN);
            const auto second = menu.as<MenuFlyout>().Items().GetAt(1);
            for (int frame = 0; frame < 30 && second.FocusState() != FocusState::Keyboard; ++frame) co_await NextNativeFrame();
            std::fprintf(stderr, "WinUI command focus after Down: second=%d visible=%d\n",
                static_cast<int>(second.FocusState()), !invisible(second.FocusVisualPrimaryBrush()));
            winrt::check_hresult(menu.IsOpen() && second.FocusState() == FocusState::Keyboard &&
                !invisible(second.FocusVisualPrimaryBrush()) && !invisible(second.FocusVisualSecondaryBrush()) ? S_OK : E_FAIL);
            postKey(VK_ESCAPE);
            for (int frame = 0; frame < 30 && menu.IsOpen(); ++frame) co_await NextNativeFrame();
            winrt::check_hresult(!menu.IsOpen() ? S_OK : E_FAIL);
        }
        co_await CloseNativeFlyout(menu);
        winrt::check_hresult(!invisible(first.FocusVisualPrimaryBrush()) && !invisible(first.FocusVisualSecondaryBrush()) ? S_OK : E_FAIL);
    }
    ++stage;
    const auto add = g_panel.addTag;
    const auto menu = add.Flyout().as<MenuFlyout>();
    winrt::check_hresult(add.Focus(FocusState::Keyboard) ? S_OK : E_FAIL);
    postKey(VK_SPACE);
    for (int frame = 0; frame < 30 && !menu.IsOpen(); ++frame) co_await NextNativeFrame();
    const auto first = menu.Items().GetAt(0);
    co_await AwaitNativeLoaded(first);
    std::fprintf(stderr, "WinUI keyboard open: state=%d visible=%d\n",
        static_cast<int>(first.FocusState()), !invisible(first.FocusVisualPrimaryBrush()));
    // An inactive test island may not assign initial focus. This test checks
    // whether the actual keyboard opening preserves the system brushes.
    winrt::check_hresult(menu.IsOpen() && first.UseSystemFocusVisuals() &&
        !invisible(first.FocusVisualPrimaryBrush()) && !invisible(first.FocusVisualSecondaryBrush()) ? S_OK : E_FAIL);
    co_await CloseNativeFlyout(menu);
}

// Runs with the shell suite's recording bridge: no clipboard, database or paste target.
winrt::Windows::Foundation::IAsyncAction CheckSearchSendFailure(const std::vector<std::string> &requests, std::uint32_t &stage) {
    using namespace winrt::Windows::Data::Json;
    using namespace winrt::Microsoft::UI::Xaml;
    using namespace vpaste::winui;
    const auto result = [](const wchar_t *payload, std::uint64_t id = 0) {
        auto response = JsonObject::Parse(payload);
        response.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(id ? id : g_latestQueryId)));
        ApplyResponse(winrt::to_string(response.Stringify()));
    };
    const auto enter = [] { (void)HandleMainKey({.key=VK_RETURN, .area=InputArea::Search}); };
    const auto pastes = [&] {
        std::vector<std::wstring> hashes;
        for (const auto &bytes : requests) {
            const auto message = JsonObject::Parse(winrt::to_hstring(bytes));
            if (message.GetNamedString(L"op") == L"paste") hashes.emplace_back(message.GetNamedString(L"hash"));
        }
        return hashes;
    };
    ShowSearch();
    winrt::check_hresult(g_panel.searchButton.Visibility() == Visibility::Collapsed &&
        g_panel.searchField.Children().Size() == 2 && g_panel.searchField.Children().GetAt(1) == g_panel.search &&
        g_panel.search.Visibility() == Visibility::Visible ? S_OK : E_FAIL);
    stage = 301;
    SetSearchText(L"phase-one A"); RequestHistory();
    result(LR"({"op":"query","data":{"items":[{"hash":"synthetic-A","itemType":"Text"}]}})");
    enter();
    const auto before = pastes();
    winrt::check_hresult(before == std::vector<std::wstring>{L"synthetic-A"} ? S_OK : E_FAIL);
    {
        // P0-1 防闪验证：① 250ms 内快速返回的查询全程不显示蓝条；② 超过 250ms 未返回时显示并开启不确定动画，返回后立即隐藏停用。
        const winrt::apartment_context ui;
        RequestHistory();
        winrt::check_hresult(g_panel.loading.Visibility() == Visibility::Collapsed &&
            !g_panel.loading.IsIndeterminate() && g_loadingTimer && g_loadingTimer.IsRunning() ? S_OK : E_FAIL);
        result(LR"({"op":"query","data":{"items":[{"hash":"synthetic-A","itemType":"Text"}]}})");
        winrt::check_hresult(g_panel.loading.Visibility() == Visibility::Collapsed &&
            !g_panel.loading.IsIndeterminate() && !g_loadingTimer.IsRunning() ? S_OK : E_FAIL);
        RequestHistory();
        co_await winrt::resume_after(std::chrono::milliseconds(350));
        co_await ui;
        for (int frame = 0; frame < 10 && g_panel.loading.Visibility() != Visibility::Visible; ++frame)
            co_await NextNativeFrame();
        std::fprintf(stderr, "WinUI loading delay probe: vis=%d indet=%d running=%d searching=%d hashes=%zu\n",
            g_panel.loading.Visibility() == Visibility::Visible ? 1 : 0,
            g_panel.loading.IsIndeterminate() ? 1 : 0,
            g_loadingTimer && g_loadingTimer.IsRunning() ? 1 : 0,
            IsHistorySearching() ? 1 : 0,
            g_hashes.size());
        winrt::check_hresult(g_panel.loading.Visibility() == Visibility::Visible &&
            g_panel.loading.IsIndeterminate() ? S_OK : E_FAIL);
        result(LR"({"op":"query","data":{"items":[{"hash":"synthetic-A","itemType":"Text"}]}})");
        winrt::check_hresult(g_panel.loading.Visibility() == Visibility::Collapsed &&
            !g_panel.loading.IsIndeterminate() && !g_loadingTimer.IsRunning() ? S_OK : E_FAIL);
    }
    stage = 302;
    RequestHistory(); // A refresh is still outstanding when B fails to dispatch.
    // Exceed the real send budget, keeping the callback installed to catch an
    // accidental paste. A and B never refer to the same synthetic record.
    SetSearchText(winrt::hstring{L"phase-one B " + std::wstring(MaxRequestBytes, L'b')});
    const auto beforeFailure = g_latestQueryId;
    winrt::check_hresult(g_panel.loading.Visibility() == Visibility::Collapsed &&
        !g_panel.loading.IsIndeterminate() && g_loadingTimer && g_loadingTimer.IsRunning() ? S_OK : E_FAIL);
    enter();
    const auto afterFailure = pastes();
    if (afterFailure.size() > before.size()) std::fprintf(stderr, "WinUI search send failure pasted %s\n",
        winrt::to_string(afterFailure.back()).c_str());
    winrt::check_hresult(g_latestQueryId == beforeFailure && afterFailure == before && !g_searchSubmitRequestId ? S_OK : E_FAIL);
    result(LR"({"op":"query","data":{"items":[{"hash":"late-A","itemType":"Text"}]}})", beforeFailure);
    winrt::check_hresult(g_panel.staleHistory.IsOpen() && g_panel.staleHistory.ActionButton().IsEnabled() &&
        g_hashes == before && !PointerHistoryAllowed() ? S_OK : E_FAIL);
    const auto beforeStaleAction = requests.size();
    DeleteCard(L"synthetic-A");
    for (auto op : {L"paste", L"pastePlain", L"quickPaste", L"delete"}) (void)SendRequest(op, L"synthetic-A");
    winrt::check_hresult(requests.size() == beforeStaleAction ? S_OK : E_FAIL);
    stage = 303;
    SetSearchText(L"phase-one B"); enter();
    result(LR"({"op":"query","data":{"items":[{"hash":"synthetic-B","itemType":"Text"}]}})");
    winrt::check_hresult(pastes() == std::vector<std::wstring>{L"synthetic-A", L"synthetic-B"} ? S_OK : E_FAIL);
    stage = 304;
    SetSearchText(L"phase-one no match"); enter();
    result(LR"({"op":"query","data":{"items":[]}})");
    enter();
    winrt::check_hresult(pastes().size() == 2 && !g_searchSubmitRequestId &&
        g_panel.resetFilters.Visibility() == Visibility::Visible && !g_panel.staleHistory.IsOpen() ? S_OK : E_FAIL);
    stage = 305;
    SetSearchText(winrt::hstring{std::wstring(MaxRequestBytes, L'c')});
    enter();
    winrt::check_hresult(pastes().size() == 2 && !g_searchSubmitRequestId && g_panel.emptyState.Visibility() == Visibility::Visible &&
        g_panel.retry.Visibility() == Visibility::Visible && g_panel.resetFilters.Visibility() == Visibility::Collapsed ? S_OK : E_FAIL);
    stage = 306;
    SetSearchText(L"draft"); enter();
    const auto previous = g_latestQueryId;
    SearchCompositionChanged(true, L"candidate");
    const auto beforeComposition = requests.size();
    enter(); RequestHistory();
    winrt::check_hresult(!HandleMainKey({.key=VK_ESCAPE, .area=InputArea::Search, .searchHasText=true}) &&
        requests.size() == beforeComposition && !g_searchSubmitRequestId ? S_OK : E_FAIL);
    SearchCompositionChanged(false, L"draft"); // Same text as the retired request.
    result(LR"({"op":"query","data":{"items":[{"hash":"late-draft","itemType":"Text"}]}})", previous);
    winrt::check_hresult(g_hashes.empty() && g_searchTimer.IsRunning() ? S_OK : E_FAIL);
    enter();
    result(LR"({"op":"query","error":"Controlled query failure"})");
    winrt::check_hresult(pastes().size() == 2 && !g_searchSubmitRequestId && g_panel.retry.Visibility() == Visibility::Visible ? S_OK : E_FAIL);
    stage = 307;
    RequestHistory(); enter(); // A retry can succeed after a deferred Enter is canceled.
    (void)HandleMainKey({.key=VK_ESCAPE, .area=InputArea::Other, .searchHasText=true});
    result(LR"({"op":"query","data":{"items":[{"hash":"canceled","itemType":"Text"}]}})");
    winrt::check_hresult(SearchText().empty() && g_hashes.empty() && !g_searchSubmitRequestId &&
        g_panel.search.Visibility() == Visibility::Visible && pastes().size() == 2 ? S_OK : E_FAIL);
    (void)HandleMainKey({.key=VK_ESCAPE, .repeated=true, .area=InputArea::Other});
    winrt::check_hresult(g_panel.search.Visibility() == Visibility::Visible ? S_OK : E_FAIL);
    (void)HandleMainKey({.key=VK_ESCAPE, .area=InputArea::Other});
    RequestHistory(); result(LR"({"op":"query","data":{"items":[]}})");
    winrt::check_hresult(g_panel.search.Visibility() == Visibility::Collapsed &&
        g_panel.emptyState.Children().GetAt(1).as<winrt::Microsoft::UI::Xaml::Controls::TextBlock>().Text() ==
            Text(L"Your clipboard shelf is empty") ? S_OK : E_FAIL);
    stage = 308;
    RequestHistory();
    const auto twoRows = LR"({"op":"query","data":{"items":[{"hash":"synthetic-A","itemType":"Text"},{"hash":"synthetic-B","itemType":"Text"}]}})";
    result(twoRows);
    g_panel.history.SelectedIndex(-1);
    (void)HandleMainKey({.key=VK_RETURN});
    winrt::check_hresult(pastes().size() == 2 ? S_OK : E_FAIL);
    g_panel.history.SelectedIndex(1);
    RequestHistory();
    const auto beforeRefreshAction = requests.size();
    DeleteCard(L"synthetic-B");
    (void)SendRequest(L"paste", L"synthetic-B");
    winrt::check_hresult(requests.size() == beforeRefreshAction ? S_OK : E_FAIL);
    (void)HandleMainKey({.key=VK_RETURN});
    result(LR"({"op":"query","data":{"items":[{"hash":"synthetic-A","itemType":"Text"}]}})");
    winrt::check_hresult(pastes().size() == 2 && !g_searchSubmitRequestId ? S_OK : E_FAIL);
    RequestHistory(); result(twoRows);
    g_panel.history.SelectedIndex(1);
    (void)HandleMainKey({.key=VK_RETURN});
    winrt::check_hresult(pastes().size() == 3 && pastes().back() == L"synthetic-B" ? S_OK : E_FAIL);
    RequestHistory();
    (void)HandleMainKey({.key=VK_RETURN, .shift=true});
    result(twoRows);
    const auto plain = JsonObject::Parse(winrt::to_hstring(requests.back()));
    winrt::check_hresult(plain.GetNamedString(L"op") == L"pastePlain" && plain.GetNamedString(L"hash") == L"synthetic-B" ? S_OK : E_FAIL);
    (void)HandleMainKey({.key='1', .alt=true});
    const auto quick = JsonObject::Parse(winrt::to_hstring(requests.back()));
    winrt::check_hresult(quick.GetNamedString(L"op") == L"quickPaste" && quick.GetNamedString(L"hash") == L"synthetic-A" ? S_OK : E_FAIL);
    stage = 309;
    ToggleQueueSelectionMode();
    RequestHistory(); enter(); result(twoRows);
    winrt::check_hresult(pastes().size() == 3 && g_queueSelectedHashes == std::vector<std::wstring>{L"synthetic-A"} ? S_OK : E_FAIL);
    ToggleQueueSelectionMode();
    stage = 310;
    ShowSearch(); SetSearchText(L"tag:Work");
    SelectBuiltinCategory(1); enter();
    result(LR"({"op":"query","error":"Controlled filter failure"})");
    const auto failed = g_latestQueryId;
    const auto invoke = [](Controls::Button const &button) {
        Automation::Peers::FrameworkElementAutomationPeer::CreatePeerForElement(button)
            .GetPattern(Automation::Peers::PatternInterface::Invoke).as<Automation::Provider::IInvokeProvider>().Invoke();
    };
    co_await NextNativeFrame();
    invoke(g_panel.staleHistory.ActionButton().as<Controls::Button>());
    co_await NextNativeFrame();
    winrt::check_hresult(g_latestQueryId > failed && !g_searchSubmitRequestId && g_historyLoading && !g_panel.staleHistory.IsOpen() ? S_OK : E_FAIL);
    const auto retry = JsonObject::Parse(winrt::to_hstring(requests.back()));
    winrt::check_hresult(retry.GetNamedString(L"op") == L"query" && retry.GetNamedString(L"query") == L"tag:Work" &&
        retry.GetNamedString(L"filter") == L"favorite" ? S_OK : E_FAIL);
    result(LR"({"op":"query","data":{"items":[]}})");
    co_await NextNativeFrame();
    invoke(g_panel.resetFilters);
    co_await NextNativeFrame();
    winrt::check_hresult(SearchText().empty() && FilterIndex() == 0 && pastes().size() == 3 ? S_OK : E_FAIL);
    enter();
    result(LR"({"op":"query","data":{"items":"invalid"}})");
    winrt::check_hresult(g_historyFailed && !g_searchSubmitRequestId &&
        g_panel.retry.Visibility() == Visibility::Visible && pastes().size() == 3 ? S_OK : E_FAIL);
    const auto inSearch = [] {
        return MainInputArea(Input::FocusManager::GetFocusedElement(g_panel.root.XamlRoot())) == vpaste::winui::InputArea::Search;
    };
    stage = 311;
    ShowSearch();
    for (int frame = 0; frame < 30 && !inSearch(); ++frame) co_await NextNativeFrame();
    winrt::check_hresult(inSearch() ? S_OK : E_FAIL);
    RequestHistory(); enter();
    winrt::check_hresult(g_searchSubmitRequestId == g_latestQueryId && g_searchSubmitRequestId ? S_OK : E_FAIL);
    g_panel.settings.Focus(FocusState::Keyboard);
    for (int frame = 0; frame < 30 && (inSearch() || g_searchSubmitRequestId); ++frame) co_await NextNativeFrame();
    winrt::check_hresult(g_panel.search.Visibility() == Visibility::Collapsed ? S_OK : E_FAIL);
    result(twoRows);
    winrt::check_hresult(!g_searchSubmitRequestId && pastes().size() == 3 ? S_OK : E_FAIL);
    stage = 312;
    ShowSearch(); SetSearchText(L"phase-one B");
    for (int frame = 0; frame < 30 && !inSearch(); ++frame) co_await NextNativeFrame();
    winrt::check_hresult(inSearch() ? S_OK : E_FAIL);
    enter();
    const auto beforeBlur = pastes().size();
    g_panel.settings.Focus(FocusState::Keyboard);
    for (int frame = 0; frame < 30 && (inSearch() || g_searchSubmitRequestId); ++frame) co_await NextNativeFrame();
    result(twoRows);
    const bool canceledOnFocusChange = g_panel.search.Visibility() == Visibility::Visible && pastes().size() == beforeBlur;
    ShowSearch(); RequestHistory(); enter();
    const auto beforeDeactivate = pastes().size();
    SendMessageW(g_panel.window, WM_ACTIVATE, WA_INACTIVE, 0);
    result(twoRows);
    const bool canceledOnDeactivate = pastes().size() == beforeDeactivate;
    ShowSearch(); RequestHistory(); enter();
    const auto beforeOcr = pastes().size();
    ApplyResponse(R"({"id":0,"op":"imageOcrUpdated","data":{}})");
    const auto firstRefresh = g_latestQueryId;
    SendMessageW(g_panel.window, kRefreshHistory, 0, 0);
    result(twoRows, firstRefresh);
    const auto afterOldReply = pastes().size();
    result(LR"({"op":"query","data":{"items":[{"hash":"synthetic-B","itemType":"Text"}]}})");
    const auto finalPastes = pastes();
    const bool followedRefresh = afterOldReply == beforeOcr && finalPastes.size() == beforeOcr + 1 && finalPastes.back() == L"synthetic-B";
    std::fprintf(stderr, "WinUI deferred Enter: fieldBlurCanceled=%d deactivationCanceled=%d latestRefreshPasted=%d\n",
        canceledOnFocusChange, canceledOnDeactivate, followedRefresh);
    winrt::check_hresult(canceledOnFocusChange && canceledOnDeactivate && followedRefresh ? S_OK : E_FAIL);
    stage = 313;
    SetQueueViewActive(true);
    RequestHistory(); enter();
    winrt::check_hresult(g_queueSelectionMode && g_queueSelectedHashes.empty() && g_searchSubmitRequestId ? S_OK : E_FAIL);
    const auto beforeQueueExit = pastes().size();
    SetQueueViewActive(false);
    result(twoRows);
    winrt::check_hresult(!g_queueSelectionMode && !g_searchSubmitRequestId && pastes().size() == beforeQueueExit ? S_OK : E_FAIL);
    RequestHistory(); enter();
    SetQueueViewActive(true);
    result(twoRows);
    winrt::check_hresult(g_queueSelectionMode && !g_searchSubmitRequestId && g_queueSelectedHashes.empty() ? S_OK : E_FAIL);
    SetQueueViewActive(false);
}

winrt::Windows::Foundation::IAsyncAction CheckHistoryRemoval(
    std::vector<std::string> const &requests, std::uint32_t &stage) {
    using namespace winrt::Microsoft::UI::Xaml;
    using namespace winrt::Windows::Data::Json;
    using vpaste::winui::InputArea;
    const auto require = [](bool value) { winrt::check_hresult(value ? S_OK : E_FAIL); };
    const auto apply = [](const wchar_t *reply, std::uint64_t id) {
        const auto response = JsonObject::Parse(reply);
        response.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(id)));
        ApplyResponse(winrt::to_string(response.Stringify()));
    };
    const auto query = [&](const wchar_t *reply) {
        RequestHistory();
        apply(reply, g_latestQueryId);
    };
    const auto mutation = [&](const wchar_t *reply) {
        require(g_historyRemovalRequest != 0);
        apply(reply, g_historyRemovalRequest);
    };
    const auto requestCount = [&](std::wstring_view op) {
        return std::count_if(requests.begin(), requests.end(), [&](const auto &bytes) {
            return std::wstring_view{JsonObject::Parse(winrt::to_hstring(bytes)).GetNamedString(L"op")} == op;
        });
    };
    const auto expectDelete = [&](const wchar_t *hash, int id) {
        const auto request = JsonObject::Parse(winrt::to_hstring(requests.back()));
        require(request.GetNamedString(L"op") == L"delete" &&
                request.GetNamedString(L"hash") == hash && request.GetNamedNumber(L"recordId") == id);
    };
    const auto nextReconciliation = [&]() -> winrt::Windows::Foundation::IAsyncAction {
        require(g_historyRemovalTimer.IsRunning());
        const auto previous = g_latestQueryId;
        const auto queries = requestCount(L"query");
        for (int i = 0; i < 60 && g_latestQueryId == previous; ++i) co_await NextNativeFrame();
        require(!g_historyRemovalTimer.IsRunning() && requestCount(L"query") == queries + 1);
    };
    const auto full = LR"({"op":"query","data":{"removalUndo":null,"items":[
        {"id":40,"hash":"before"},{"id":39,"hash":"one","itemType":"Image","hasOcrText":true},
        {"id":38,"hash":"two"},{"id":37,"hash":"three"},{"id":36,"hash":"four"},
        {"id":35,"hash":"five"},{"id":34,"hash":"after"}]}})";
    const auto reconciled = LR"({"op":"query","data":{"removalUndo":71,"items":[
        {"id":40,"hash":"before"},{"id":38,"hash":"two"},{"id":34,"hash":"after"}]}})";
    WindowProc(g_panel.window, kSetLanguage, true, 0);
    query(full);
    stage = 3400;
    const auto departure = FindCard(L"one")->frame;
    const auto survivor = FindCard(L"after")->frame;
    co_await AwaitNativeLoaded(departure);
    g_panel.history.SelectedIndex(1);
    RequestHistory(true, true);
    const auto oldQuery = g_latestQueryId;
    const auto queries = requestCount(L"query");
    HandleMainKey({.key=VK_DELETE});
    expectDelete(L"one", 39);
    const auto firstRequest = g_historyRemovalRequest;
    std::uint32_t position{};
    require(!g_panel.deletionDialog && !FindCard(L"one") &&
        !g_panel.history.Items().IndexOf(departure, position) && g_selectedHash == L"two");

    stage = 3401;
    HandleMainKey({.key=VK_DELETE, .repeated=true});
    DeleteCard(L"one");
    require(g_selectedHash == L"two" && g_historyRemovalQueue.size() == 1);
    HandleMainKey({.key=VK_DELETE});
    HandleMainKey({.key=VK_DELETE});
    DeleteCard(L"four");
    HandleMainKey({.key=VK_DELETE});
    require(g_hashes == std::vector<std::wstring>{L"before", L"after"} &&
        g_panel.history.Items().Size() == 2 && g_panel.history.SelectedIndex() == 1 &&
        g_selectedHash == L"after" && FindCard(L"after")->frame == survivor &&
        firstRequest == g_historyRemovalRequest && g_historyRemovalQueue.size() == 5);
    apply(full, oldQuery);
    require(g_hashes == std::vector<std::wstring>{L"before", L"after"} && g_selectedHash == L"after");

    stage = 3402;
    mutation(LR"({"op":"delete","data":{"removalUndo":67,"removedHash":"one"}})");
    expectDelete(L"two", 38);
    require(!g_panel.undoDelete.IsEnabled() && !g_historyRemovalTimer.IsRunning() &&
        g_panel.historyRemovalNotice.Visibility() == Visibility::Visible &&
        !g_panel.historyRemovalNotice.IsHitTestVisible() && !g_panel.feedback.IsOpen());
    const auto beforeUndo = requests.size();
    HandleMainKey({.key='Z', .control=true});
    require(requests.size() == beforeUndo);
    mutation(LR"({"op":"delete","error":"Synthetic removal failed"})");
    expectDelete(L"three", 37);
    require(g_panel.feedback.IsOpen() && g_removalUndo == 67);
    mutation(LR"({"op":"delete","data":{"removalUndo":69,"removedHash":"three"}})");
    expectDelete(L"four", 36);
    mutation(LR"({"op":"delete","data":{"removalUndo":70,"removedHash":"four"}})");
    expectDelete(L"five", 35);
    // Simulate a same-view refresh already in flight when the last commit lands.
    RequestHistory(true, true);
    const auto stale = g_latestQueryId;
    mutation(LR"({"op":"delete","data":{"removalUndo":71,"removedHash":"five"}})");
    apply(full, stale);
    require(!FindCard(L"five") && g_selectedHash == L"after" && g_removalUndo == 71 &&
        g_panel.undoDelete.IsEnabled() && requestCount(L"query") == queries + 1);
    WindowProc(g_panel.window, kRefreshHistory, 0, 0);
    require(g_latestQueryId == stale);

    stage = 3403;
    co_await nextReconciliation();
    require(HistoryRowsCurrent());
    apply(reconciled, g_latestQueryId);
    require(g_hashes == std::vector<std::wstring>{L"before", L"two", L"after"} &&
        g_panel.history.SelectedIndex() == 2 && g_selectedHash == L"after" && FindCard(L"after")->frame == survivor &&
        g_panel.undoDelete.Visibility() == Visibility::Visible &&
        Automation::AutomationProperties::GetName(g_panel.undoDelete) == L"Undo deletion");

    stage = 3404;
    const auto beforeKeys = requests.size();
    HandleMainKey({.key='Z', .control=true, .shift=true});
    HandleMainKey({.key='Z', .control=true, .alt=true});
    HandleMainKey({.key='Z', .control=true, .meta=true});
    HandleMainKey({.key='Z', .control=true, .repeated=true});
    HandleMainKey({.key='Z', .control=true, .area=InputArea::Search});
    HandleMainKey({.key='Z', .control=true, .blocked=true});
    require(requests.size() == beforeKeys);
    HandleMainKey({.key='Z', .control=true});
    require(JsonObject::Parse(winrt::to_hstring(requests.back())).GetNamedNumber(L"removalUndo") == 71);
    mutation(LR"({"op":"undoDelete","error":"Record already exists"})");
    require(g_panel.undoDelete.IsEnabled() && g_panel.feedback.Message() == L"Record already exists");

    stage = 3405;
    Automation::Peers::FrameworkElementAutomationPeer::CreatePeerForElement(g_panel.undoDelete)
        .GetPattern(Automation::Peers::PatternInterface::Invoke).as<Automation::Provider::IInvokeProvider>().Invoke();
    co_await NextNativeFrame();
    mutation(LR"({"op":"undoDelete","data":{"restored":true,"removalUndo":null}})");
    co_await nextReconciliation();
    apply(LR"({"op":"query","data":{"removalUndo":null,"items":[
        {"id":40,"hash":"before"},{"id":38,"hash":"two"},{"id":35,"hash":"five"},{"id":34,"hash":"after"}]}})",
        g_latestQueryId);
    require(g_hashes == std::vector<std::wstring>{L"before", L"two", L"five", L"after"} &&
        FindCard(L"five")->recordId == 35 && g_selectedHash == L"after" &&
        g_panel.undoDelete.Visibility() == Visibility::Collapsed);

    stage = 3406;
    HandleMainKey({.key=VK_DELETE});
    expectDelete(L"after", 34);
    require(!FindCard(L"after") && g_selectedHash == L"five");
    mutation(LR"({"op":"delete","data":{"removalUndo":72,"removedHash":"after"}})");
    co_await nextReconciliation();
    ApplyResponse(R"({"op":"historyRemovalDiscarded","data":{}})");
    apply(LR"({"op":"query","data":{"removalUndo":72,"items":[
        {"id":40,"hash":"before"},{"id":38,"hash":"two"},{"id":35,"hash":"five"}]}})", g_latestQueryId);
    require(g_panel.undoDelete.Visibility() == Visibility::Collapsed && g_selectedHash == L"five");
    stage = 3407;
}

winrt::Windows::Foundation::IAsyncAction CheckHistoryEdgeHover(std::uint32_t &stage) {
    using namespace winrt::Microsoft::UI::Xaml;
    using namespace winrt::Windows::Data::Json;
    const auto require = [](bool condition) { winrt::check_hresult(condition ? S_OK : E_FAIL); };
    const auto query = [] {
        RequestHistory();
        JsonArray items;
        for (int index = 0; index < 16; ++index) {
            JsonObject item;
            item.Insert(L"hash", JsonValue::CreateStringValue(L"edge-" + std::to_wstring(index)));
            items.Append(item);
        }
        JsonObject data; data.Insert(L"items", items);
        JsonObject response;
        response.Insert(L"op", JsonValue::CreateStringValue(L"query"));
        response.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(g_latestQueryId)));
        response.Insert(L"data", data);
        ApplyResponse(winrt::to_string(response.Stringify()));
    };
    stage = 3620;
    query();
    co_await AwaitHistoryOffset(0);
    const auto scroll = g_panel.historyScroll;
    constexpr double offset = 120;
    QueueHistoryOffset(offset, g_latestHistoryRequestId);
    SyncHistoryViewport();
    co_await AwaitHistoryOffset(offset);

    std::wstring left, right;
    for (std::size_t index = 0; index < g_panel.rows.size(); ++index) {
        const auto frame = g_panel.rows[index].frame;
        if (!frame.IsLoaded()) continue;
        const auto x = frame.TransformToVisual(scroll).TransformPoint({0, 0}).X;
        const auto end = x + frame.ActualWidth();
        if (x < 0 && end > 0) left = g_hashes[index];
        if (x > 0 && x < scroll.ViewportWidth() && end > scroll.ViewportWidth()) right = g_hashes[index];
    }
    std::fprintf(stderr, "WinUI edge-hover fixture: left=%ls right=%ls viewport=%.1f offset=%.1f\n",
        left.c_str(), right.c_str(), scroll.ViewportWidth(), scroll.HorizontalOffset());
    require(!left.empty() && !right.empty());
    stage = 3621;
    const auto nativeSelection = g_panel.history.SelectedIndex();
    for (const auto &hash : {right, left, right}) {
        // 非输入桌面直接调用 PointerMoved 通过前台权限检查后的处理。
        SelectHoveredHistoryCard(hash, L"Text", false);
        for (int i = 0; i < 3; ++i) co_await NextNativeFrame();
        std::fprintf(stderr, "WinUI edge hover: target=%ls selected=%ls offset=%.1f focusScroll=%d\n",
            hash.c_str(), g_selectedHash.c_str(), scroll.HorizontalOffset(), scroll.BringIntoViewOnFocusChange());
        require(g_selectedHash == hash && g_panel.history.SelectedIndex() == nativeSelection &&
            std::abs(scroll.HorizontalOffset() - offset) <= 0.5);
    }

    stage = 3622;
    HistoryViewportInput();
    g_panel.history.ScrollIntoView(FindCard(right)->frame);
    for (int i = 0; i < 12; ++i) co_await NextNativeFrame();
    require(scroll.HorizontalOffset() > offset);
    QueueHistoryOffset(offset, g_latestHistoryRequestId);
    SyncHistoryViewport();
    co_await AwaitHistoryOffset(offset);
    require(HandleMainKey({.key=VK_RIGHT}));
    for (int i = 0; i < 12; ++i) co_await NextNativeFrame();
    require(scroll.HorizontalOffset() > offset && scroll.BringIntoViewOnFocusChange());
    HandleMainKey({.key=VK_HOME});
    for (int i = 0; i < 12; ++i) co_await NextNativeFrame();
    require(g_selectedHash == g_hashes.front() && scroll.HorizontalOffset() < offset);
    HandleMainKey({.key=VK_END});
    for (int i = 0; i < 12; ++i) co_await NextNativeFrame();
    require(g_selectedHash == g_hashes.back() && scroll.ScrollableWidth() - scroll.HorizontalOffset() < kCardWidth);
    SetSearchText(L"viewport reset");
    query();
    co_await AwaitHistoryOffset(0);
    stage = 3623;
}

winrt::Windows::Foundation::IAsyncAction CheckCardDragOutHide(
    std::vector<std::string> &requests, std::uint32_t &stage) {
    using namespace winrt::Microsoft::UI::Xaml;
    using namespace winrt::Windows::ApplicationModel::DataTransfer;
    using namespace winrt::Windows::Data::Json;
    const auto require = [](bool condition) { winrt::check_hresult(condition ? S_OK : E_FAIL); };
    const auto countOp = [&](std::size_t from, winrt::hstring const &op) {
        return static_cast<std::size_t>(std::count_if(requests.begin() + static_cast<std::ptrdiff_t>(from),
            requests.end(), [&](auto const &bytes) {
                return JsonObject::Parse(winrt::to_hstring(bytes)).GetNamedString(L"op") == op;
            }));
    };

    // 记录并还原测试期回调/状态，确保探针结束不留脏状态。
    static int visibilityFalseCount = 0;
    static int visibilityTrueCount = 0;
    static VisibilityChanged originalVisibility = nullptr;
    visibilityFalseCount = 0;
    visibilityTrueCount = 0;
    originalVisibility = g_visibilityChanged;
    struct DragOutTestGuard {
        ~DragOutTestGuard() {
            g_testDragCursorOverride.reset();
            g_hiddenForCardDrag = false;
            if (g_panel.cardDrag) g_panel.cardDrag->Cancel();
            g_visibilityChanged = originalVisibility;
        }
    } guard;
    g_visibilityChanged = +[](bool visible) {
        if (visible) ++visibilityTrueCount;
        else ++visibilityFalseCount;
        if (originalVisibility) originalVisibility(visible);
    };

    // 3600: 纯物理矩形越界几何判定（四角/顶栏/四边外 1px/负坐标多屏/高 DPI 物理矩形/无效矩形）。
    stage = 3600;
    {
        const RECT primary{0, 700, 1920, 1080};
        require(!vpaste::winui::IsCursorOutsidePanelRect(primary, POINT{0, 700}));
        require(!vpaste::winui::IsCursorOutsidePanelRect(primary, POINT{1919, 700}));
        require(!vpaste::winui::IsCursorOutsidePanelRect(primary, POINT{0, 1079}));
        require(!vpaste::winui::IsCursorOutsidePanelRect(primary, POINT{1919, 1079}));
        require(!vpaste::winui::IsCursorOutsidePanelRect(primary, POINT{640, 712}));
        require(vpaste::winui::IsCursorOutsidePanelRect(primary, POINT{640, 699}));
        require(vpaste::winui::IsCursorOutsidePanelRect(primary, POINT{640, 1080}));
        require(vpaste::winui::IsCursorOutsidePanelRect(primary, POINT{-1, 880}));
        require(vpaste::winui::IsCursorOutsidePanelRect(primary, POINT{1920, 880}));

        // 左侧副屏负坐标物理矩形
        const RECT negativeMonitor{-1920, 680, 0, 1080};
        require(!vpaste::winui::IsCursorOutsidePanelRect(negativeMonitor, POINT{-1920, 680}));
        require(!vpaste::winui::IsCursorOutsidePanelRect(negativeMonitor, POINT{-1, 1079}));
        require(vpaste::winui::IsCursorOutsidePanelRect(negativeMonitor, POINT{-1921, 850}));
        require(vpaste::winui::IsCursorOutsidePanelRect(negativeMonitor, POINT{0, 850}));
        require(vpaste::winui::IsCursorOutsidePanelRect(negativeMonitor, POINT{-960, 679}));
        require(vpaste::winui::IsCursorOutsidePanelRect(negativeMonitor, POINT{-960, 1080}));

        // 150% 高 DPI 4K 物理矩形
        const RECT highDpi{0, 1560, 3840, 2160};
        require(!vpaste::winui::IsCursorOutsidePanelRect(highDpi, POINT{0, 1560}));
        require(!vpaste::winui::IsCursorOutsidePanelRect(highDpi, POINT{3839, 2159}));
        require(vpaste::winui::IsCursorOutsidePanelRect(highDpi, POINT{1920, 1559}));
        require(vpaste::winui::IsCursorOutsidePanelRect(highDpi, POINT{3840, 1800}));

        // 退化空矩形保护
        require(!vpaste::winui::IsCursorOutsidePanelRect(RECT{100, 100, 100, 300}, POINT{50, 50}));
        require(!vpaste::winui::IsCursorOutsidePanelRect(RECT{100, 300, 400, 300}, POINT{50, 50}));
    }

    // 准备合成历史卡片并确保面板处于可见态。
    stage = 3601;
    SetVisible(true, false, false);
    co_await NextNativeFrame();
    RequestHistory();
    auto rows = JsonObject::Parse(LR"({"op":"query","data":{"items":[
        {"id":501,"hash":"drag-card-a","itemType":"Text","previewText":"Drag out fixture A"},
        {"id":502,"hash":"drag-card-b","itemType":"Text","previewText":"Drag out fixture B"}]}})");
    rows.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(g_latestHistoryRequestId)));
    ApplyResponse(winrt::to_string(rows.Stringify()));
    co_await NextNativeFrame();
    auto *card = FindCard(L"drag-card-a");
    require(card != nullptr && PanelVisible() && IsWindowVisible(g_panel.window));
    RECT panelRect{};
    require(GetWindowRect(g_panel.window, &panelRect) != FALSE);
    const POINT insidePt{panelRect.left + (panelRect.right - panelRect.left) / 2,
                         panelRect.top + (panelRect.bottom - panelRect.top) / 2};
    const POINT outsidePt{panelRect.left + (panelRect.right - panelRect.left) / 2, panelRect.top - 12};

    const auto makePreparedPackage = [](winrt::hstring const &text) {
        DataPackage pkg;
        pkg.SetText(text);
        pkg.RequestedOperation(DataPackageOperation::Copy);
        return pkg;
    };

    // (a) 面板内拖拽结束保持可见、恢复透明度并执行延迟刷新。
    stage = 3602;
    {
        g_testDragCursorOverride = insidePt;
        const auto reqStart = requests.size();
        const int prevHideCount = visibilityFalseCount;
        g_panel.cardDrag->StartForTest(card->surface, L"drag-card-a", true);
        require(g_panel.cardDrag->Active() && !g_panel.cardDrag->Ready());
        g_panel.cardDrag->CompletePreparedForTest(makePreparedPackage(L"Inside payload"));
        require(g_panel.cardDrag->Ready() && !g_hiddenForCardDrag && PanelVisible() && IsWindowVisible(g_panel.window));
        require(!MaybeHidePanelForCardDrag());
        g_historyRefreshAfterDrag = true;
        g_panel.cardDrag->Finish(card->surface, DataPackageOperation::None);
        require(!g_panel.cardDrag->Active() && !g_hiddenForCardDrag && PanelVisible() && IsWindowVisible(g_panel.window));
        require(visibilityFalseCount == prevHideCount);
        require(card->surface.Opacity() == 1.0);
        require(!g_historyRefreshAfterDrag && countOp(reqStart, L"query") >= 1 && countOp(reqStart, L"dragEnd") == 1);
    }

    // (b) deferral 未完成前即使越界也不隐藏。
    stage = 3603;
    {
        g_testDragCursorOverride = outsidePt;
        const int prevHideCount = visibilityFalseCount;
        g_panel.cardDrag->StartForTest(card->surface, L"drag-card-a", true);
        require(g_panel.cardDrag->Active() && !g_panel.cardDrag->Ready());
        require(!MaybeHidePanelForCardDrag());
        require(!g_hiddenForCardDrag && PanelVisible() && IsWindowVisible(g_panel.window));
        require(visibilityFalseCount == prevHideCount);
    }

    // (c) deferral 完成后首次越界触发 g_hiddenForCardDrag = true、绕过 Cancel()、保持 Active 与拖拽数据存活，且立刻停止轮询。
    stage = 3604;
    {
        const auto reqStart = requests.size();
        const int prevHideCount = visibilityFalseCount;
        g_panel.cardDrag->CompletePreparedForTest(makePreparedPackage(L"Drag-out payload A"));
        require(g_hiddenForCardDrag);
        require(!g_panel.dockMotion->Visible() && !IsWindowVisible(g_panel.window));
        require(!g_panel.root.IsHitTestVisible());
        require(visibilityFalseCount == prevHideCount + 1);
        require(g_panel.cardDrag->Active() && g_panel.cardDrag->Ready());
        require(!g_panel.cardDrag->PollingBoundaryForTest());
        require(countOp(reqStart, L"dragEnd") == 0);
        const auto prepared = g_panel.cardDrag->PreparedPackageForTest();
        require(prepared != nullptr && (co_await prepared.GetView().GetTextAsync()) == L"Drag-out payload A");
    }

    // (d) 越界隐藏后把指针拖回原面板坐标不闪回。
    stage = 3605;
    {
        g_testDragCursorOverride = insidePt;
        require(MaybeHidePanelForCardDrag());
        require(g_hiddenForCardDrag && !PanelVisible() && !IsWindowVisible(g_panel.window));
        require(g_panel.cardDrag->Active());
    }

    // (e) 隐藏期收到 kToggleWindow / kShowWindow / kHideWindow / kHideForQueuePaste / kFocusHistory / WM_ACTIVATE(WA_INACTIVE) / SetVisible 均不重显、不销毁拖拽源、不发 panelBlur。
    stage = 3606;
    {
        const auto reqStart = requests.size();
        const int prevShowCount = visibilityTrueCount;
        const int prevHideCount = visibilityFalseCount;
        require(static_cast<HRESULT>(WindowProc(g_panel.window, kToggleWindow, 0, 0)) == S_OK);
        require(static_cast<HRESULT>(WindowProc(g_panel.window, kShowWindow, 0, 0)) == S_OK);
        require(static_cast<HRESULT>(WindowProc(g_panel.window, kHideWindow, 0, 0)) == S_OK);
        require(static_cast<HRESULT>(WindowProc(g_panel.window, kHideForQueuePaste, 0, 0)) == S_OK);
        require(static_cast<HRESULT>(WindowProc(g_panel.window, kFocusHistory, 0, 0)) == S_OK);
        WindowProc(g_panel.window, WM_ACTIVATE, WA_INACTIVE, 0);
        SetVisible(false, false, false);
        SetVisible(true, false, false);
        require(g_hiddenForCardDrag && g_panel.cardDrag->Active() && g_panel.cardDrag->Ready());
        require(!PanelVisible() && !IsWindowVisible(g_panel.window) && !g_panel.dockMotion->Visible());
        require(visibilityTrueCount == prevShowCount && visibilityFalseCount == prevHideCount);
        require(countOp(reqStart, L"dragEnd") == 0 && countOp(reqStart, L"panelBlur") == 0);
    }

    // (f) 拖拽结束（DropCompleted）后状态归零，不强刷不弹反馈，下一次 kToggleWindow 一次即正常显示。
    stage = 3607;
    {
        g_historyRefreshAfterDrag = true;
        DismissFeedback();
        const auto reqStart = requests.size();
        g_panel.cardDrag->Finish(card->surface, DataPackageOperation::Copy);
        require(!g_hiddenForCardDrag && !g_panel.cardDrag->Active());
        require(!g_panel.dockMotion->Visible() && !IsWindowVisible(g_panel.window));
        require(!g_historyRefreshAfterDrag && !g_panel.feedback.IsOpen());
        require(card->surface.Opacity() == 1.0);
        require(countOp(reqStart, L"dragEnd") == 1 && countOp(reqStart, L"query") == 0);

        const int prevShowCount = visibilityTrueCount;
        require(static_cast<HRESULT>(WindowProc(g_panel.window, kToggleWindow, 0, 0)) == S_OK);
        co_await AwaitDockRevealForTest();
        if (g_panel.dockMotion) g_panel.dockMotion->Finish();
        co_await NextNativeFrame();
        require(PanelVisible() && IsWindowVisible(g_panel.window) && g_panel.dockMotion->Visible());
        require(g_panel.root.IsHitTestVisible());
        require(visibilityTrueCount == prevShowCount + 1);
    }

    // (f2) 33ms 兜底轮询在面板内起步后再移出面板时自动触发隐藏，且按 Esc 取消（DataPackageOperation::None）同样完整恢复。
    stage = 3608;
    {
        RECT settledRect{};
        require(GetWindowRect(g_panel.window, &settledRect) != FALSE);
        const POINT settledInside{settledRect.left + (settledRect.right - settledRect.left) / 2,
                                  settledRect.top + (settledRect.bottom - settledRect.top) / 2};
        const POINT settledOutside{settledInside.x, settledRect.top - 12};
        g_testDragCursorOverride = settledInside;
        g_panel.cardDrag->StartForTest(card->surface, L"drag-card-a", true);
        g_panel.cardDrag->CompletePreparedForTest(makePreparedPackage(L"Timer drag-out payload"));
        stage = 36081;
        require(!g_hiddenForCardDrag && PanelVisible() && g_panel.cardDrag->PollingBoundaryForTest());
        g_testDragCursorOverride = settledOutside;
        const winrt::apartment_context ui;
        for (int attempt = 0; attempt < 15 && !g_hiddenForCardDrag; ++attempt) {
            co_await winrt::resume_after(std::chrono::milliseconds(25));
            co_await ui;
        }
        stage = 36082;
        require(g_hiddenForCardDrag && !IsWindowVisible(g_panel.window) && !g_panel.cardDrag->PollingBoundaryForTest());
        require(g_panel.cardDrag->Active() && g_panel.cardDrag->Ready());

        const auto reqStart = requests.size();
        g_panel.cardDrag->Finish(card->surface, DataPackageOperation::None);
        stage = 36083;
        require(!g_hiddenForCardDrag && !g_panel.cardDrag->Active() && !IsWindowVisible(g_panel.window));
        require(countOp(reqStart, L"dragEnd") == 1);
        require(static_cast<HRESULT>(WindowProc(g_panel.window, kToggleWindow, 0, 0)) == S_OK);
        co_await AwaitDockRevealForTest();
        if (g_panel.dockMotion) g_panel.dockMotion->Finish();
        require(PanelVisible() && IsWindowVisible(g_panel.window));
    }

    // (范围隔离) 非历史卡片拖拽（如顶栏自定义标签重排，cardDrag 不活跃）时越界绝不触发拖出隐藏。
    stage = 3609;
    {
        g_testDragCursorOverride = outsidePt;
        require(!g_panel.cardDrag->Active());
        require(MaybeHidePanelForCardDrag());
        require(!g_hiddenForCardDrag && PanelVisible() && IsWindowVisible(g_panel.window));
    }

    stage = 3610;
    std::fprintf(stderr, "WinUI card drag-out hide probe: all assertions passed (stage=%u)\n", stage);
}

winrt::Windows::Foundation::IAsyncAction CheckQueueDirectExit(
    std::vector<std::string> const &requests, std::uint32_t &stage) {
    using namespace winrt::Microsoft::UI::Xaml;
    using namespace winrt::Microsoft::UI::Xaml::Controls;
    using namespace winrt::Windows::Data::Json;
    const auto invoke = [](FrameworkElement const &element) {
        Automation::Peers::FrameworkElementAutomationPeer::CreatePeerForElement(element)
            .GetPattern(Automation::Peers::PatternInterface::Invoke)
            .as<Automation::Provider::IInvokeProvider>().Invoke();
    };
    const auto countRequests = [&](winrt::hstring const &operation) {
        return std::count_if(requests.begin(), requests.end(), [&](auto const &request) {
            return JsonObject::Parse(winrt::to_hstring(request)).GetNamedString(L"op") == operation;
        });
    };
    const auto reply = [&](const wchar_t *operation, JsonObject const &data) {
        for (auto it = requests.rbegin(); it != requests.rend(); ++it) {
            auto envelope = JsonObject::Parse(winrt::to_hstring(*it));
            if (envelope.GetNamedString(L"op") != operation) continue;
            JsonObject response;
            response.Insert(L"id", envelope.GetNamedValue(L"id"));
            response.Insert(L"op", envelope.GetNamedValue(L"op"));
            response.Insert(L"data", data);
            ApplyResponse(winrt::to_string(response.Stringify()));
            return envelope;
        }
        winrt::throw_hresult(E_FAIL);
    };
    const bool previousLanguage = vpaste::winui::translations.empty();
    WindowProc(g_panel.window, kSetLanguage, true, 0);
    SetVisible(true, false, false);
    SetQueueViewActive(true);
    const auto root = g_panel.queueView->Root().as<Grid>();
    co_await AwaitNativeLoaded(root);
    const auto handle = g_panel.queueWindow->Handle();
    const auto header = root.Children().GetAt(0).as<Grid>();
    const auto closeBtn = header.Children().GetAt(1).as<Button>();
    const auto toolbar = header.Children().GetAt(2).as<StackPanel>();
    const auto clearBtn = toolbar.Children().GetAt(toolbar.Children().Size() - 1).as<Button>();
    const auto feedback = root.Children().GetAt(3).as<InfoBar>();
    const auto bar = root.Children().GetAt(root.Children().Size() - 1).as<Border>();
    const auto layout = bar.Child().as<Grid>();
    const auto actions = layout.Children().GetAt(1).as<StackPanel>();
    const auto keep = actions.Children().GetAt(0).as<Button>();
    const auto clearConfirm = actions.Children().GetAt(1).as<Button>();
    const auto rows = root.Children().GetAt(1).as<ScrollViewer>().Content().as<StackPanel>();
    const auto asked = countRequests(L"queueClose");
    const auto cleared = countRequests(L"queueClear");

    // 非空队列点击顶栏队列按钮、浮窗关闭按钮与系统关闭，均直接发送 queueClose 且不弹退出确认条。
    stage = 3299;
    ApplyResponse(R"({"op":"queueStateUpdate","data":{"active":true,"revision":2000,"items":[{"hash":"exit-first"},{"hash":"exit-second"}]}})");
    co_await NextNativeFrame();
    invoke(g_panel.queueOpen);
    invoke(closeBtn);
    SendMessageW(handle, WM_CLOSE, 0, 0);
    co_await NextNativeFrame();
    winrt::check_hresult(IsWindowVisible(handle) && (GetWindowLongPtrW(handle, GWL_EXSTYLE) & WS_EX_NOACTIVATE) &&
        bar.Visibility() == Visibility::Collapsed && rows.Children().Size() == 2 &&
        countRequests(L"queueClose") == asked + 3 ? S_OK : E_FAIL);

    // 粘贴中（busy）拒绝退出时，在队列窗展示错误且完整保留队列项。
    stage = 3300;
    ApplyResponse(R"({"id":9991,"op":"queueClose","error":"Paste in progress. Please try again shortly."})");
    co_await NextNativeFrame();
    winrt::check_hresult(g_queueViewActive && IsWindowVisible(handle) &&
        feedback.IsOpen() && feedback.Message() == Text(L"Paste in progress. Please try again shortly.") &&
        rows.Children().Size() == 2 ? S_OK : E_FAIL);

    // Clear Queue 内联二次确认条保持完整可用（保留取消与确认清空）。
    stage = 3301;
    invoke(clearBtn);
    co_await NextNativeFrame();
    winrt::check_hresult(bar.Visibility() == Visibility::Visible &&
        winrt::unbox_value<winrt::hstring>(keep.Content()) == L"Keep" &&
        winrt::unbox_value<winrt::hstring>(clearConfirm.Content()) == L"Clear queue" ? S_OK : E_FAIL);
    invoke(keep);
    co_await NextNativeFrame();
    winrt::check_hresult(bar.Visibility() == Visibility::Collapsed &&
        countRequests(L"queueClear") == cleared && rows.Children().Size() == 2 ? S_OK : E_FAIL);
    invoke(clearBtn);
    co_await NextNativeFrame();
    invoke(clearConfirm);
    co_await NextNativeFrame();
    winrt::check_hresult(bar.Visibility() == Visibility::Collapsed &&
        countRequests(L"queueClear") == cleared + 1 ? S_OK : E_FAIL);

    // 直接退出收到 active:false 后关闭浮窗并清空临时行。
    stage = 3302;
    // Complete the Clear Queue request before starting a new queue session.
    reply(L"queueClear", JsonObject::Parse(LR"({"active":true,"revision":2001,"items":[]})"));
    ApplyResponse(R"({"op":"queueStateUpdate","data":{"active":false,"revision":2001,"items":[]}})");
    co_await NextNativeFrame();
    winrt::check_hresult(!g_queueViewActive && !IsWindowVisible(handle) &&
        bar.Visibility() == Visibility::Collapsed && rows.Children().Size() == 0 ? S_OK : E_FAIL);

    stage = 3303;
    SetQueueViewActive(true);
    ApplyResponse(R"({"op":"queueStateUpdate","data":{"active":true,"revision":2002,
        "items":[{"hash":"a"},{"hash":"b"},{"hash":"c"}]}})");
    co_await NextNativeFrame();
    const auto undoRemoval = toolbar.Children().GetAt(0).as<Button>();
    const auto pasteUndo = root.Children().GetAt(4).as<Border>();
    winrt::check_hresult(undoRemoval.Visibility() == Visibility::Collapsed ? S_OK : E_FAIL);
    const auto foreground = GetForegroundWindow();
    const auto countRemoved = countRequests(L"queueRemove");
    const auto rowActions = rows.Children().GetAt(1).as<Border>().Child().as<Grid>().Children().GetAt(1).as<StackPanel>();
    invoke(rowActions.Children().GetAt(0).as<Button>());
    co_await NextNativeFrame();
    auto removed = JsonObject::Parse(LR"({"active":true,"revision":2003,"removalUndo":2003,
        "undoHash":"pasted","items":[{"hash":"a"},{"hash":"c"}]})");
    removed.Insert(L"undoExpiresAt", JsonValue::CreateNumberValue(static_cast<double>(
        std::chrono::duration_cast<std::chrono::milliseconds>(std::chrono::system_clock::now().time_since_epoch()).count() + 60'000)));
    winrt::check_hresult(countRequests(L"queueRemove") == countRemoved + 1 &&
        reply(L"queueRemove", removed).GetNamedString(L"hash") == L"b" ? S_OK : E_FAIL);
    co_await NextNativeFrame();
    stage = 3304;
    winrt::check_hresult(rows.Children().Size() == 2 && undoRemoval.IsEnabled() &&
        undoRemoval.Visibility() == Visibility::Visible && pasteUndo.Visibility() == Visibility::Visible &&
        Automation::AutomationProperties::GetName(undoRemoval) == L"Restore to queue" &&
        header.ColumnDefinitions().GetAt(0).ActualWidth() == header.ColumnDefinitions().GetAt(2).ActualWidth() &&
        GetForegroundWindow() == foreground && (GetWindowLongPtrW(handle, GWL_EXSTYLE) & WS_EX_NOACTIVATE) ? S_OK : E_FAIL);
    invoke(undoRemoval);
    co_await NextNativeFrame();
    auto restored = JsonObject::Parse(removed.Stringify());
    restored.Insert(L"revision", JsonValue::CreateNumberValue(2004));
    restored.Insert(L"removalUndo", JsonValue::CreateNullValue());
    restored.Insert(L"items", JsonArray::Parse(LR"([{"hash":"a"},{"hash":"b"},{"hash":"c"}])"));
    stage = 3305;
    winrt::check_hresult(reply(L"queueUndoRemove", restored).GetNamedNumber(L"removalUndo") == 2003 &&
        rows.Children().Size() == 3 && undoRemoval.Visibility() == Visibility::Collapsed &&
        winrt::unbox_value<winrt::hstring>(rows.Children().GetAt(1).as<Border>().Tag()) == L"b" &&
        pasteUndo.Visibility() == Visibility::Visible && GetForegroundWindow() == foreground ? S_OK : E_FAIL);
    SetQueueViewActive(false);
    WindowProc(g_panel.window, kSetLanguage, previousLanguage, 0);
}

winrt::Windows::Foundation::IAsyncAction TestSearchOmnibar(std::uint32_t &stage) {
    using namespace winrt::Microsoft::UI::Xaml;
    using namespace winrt::Microsoft::UI::Xaml::Controls;
    using winrt::Windows::Storage::StorageFolder;
    const auto trigger = g_panel.searchButton;
    const auto field = g_panel.searchField;
    const auto lead = g_panel.searchLead;
    const auto editor = g_panel.search;
    const auto invisible = [](const Media::Brush &brush) {
        const auto solid = brush.try_as<Media::SolidColorBrush>();
        return solid && solid.Color().A == 0;
    };
    const auto invoke = [](const Button &button) {
        using namespace Automation;
        Peers::FrameworkElementAutomationPeer::CreatePeerForElement(button)
            .GetPattern(Peers::PatternInterface::Invoke).as<Provider::IInvokeProvider>().Invoke();
    };
    const auto bounds = [](const FrameworkElement &element, const UIElement &relativeTo) {
        return element.TransformToVisual(relativeTo).TransformBounds(
            {0, 0, static_cast<float>(element.ActualWidth()), static_cast<float>(element.ActualHeight())});
    };
    const auto alignedWithHeader = [&](const FrameworkElement &search) {
        const auto center = [&](const FrameworkElement &element) {
            const auto rect = bounds(element, g_panel.header);
            return rect.Y + rect.Height / 2;
        };
        return std::abs(center(search) - g_panel.header.ActualHeight() / 2) < 0.75 &&
            std::abs(center(search) - center(g_panel.queueOpen)) < 0.75 &&
            std::abs(center(search) - center(g_panel.settings)) < 0.75 &&
            bounds(search, g_panel.header).X + search.ActualWidth() <= bounds(g_panel.tabIndicatorHost, g_panel.header).X;
    };
    const auto centered = [&](const Button &button) {
        const auto glyph = bounds(button.Content().as<AnimatedIcon>(), button);
        return std::abs(glyph.X + glyph.Width / 2 - button.ActualWidth() / 2) < 0.5 &&
            std::abs(glyph.Y + glyph.Height / 2 - button.ActualHeight() / 2) < 0.5;
    };
    const auto resources = Markup::XamlReader::Load(LR"(
      <Grid xmlns="http://schemas.microsoft.com/winfx/2006/xaml/presentation"
            xmlns:x="http://schemas.microsoft.com/winfx/2006/xaml" Opacity="0" IsHitTestVisible="False">
        <Border x:Name="Rest" Background="{ThemeResource ControlFillColorDefaultBrush}"
                BorderBrush="{ThemeResource CircleElevationBorderBrush}"/>
        <Border x:Name="TriggerHover" Background="{ThemeResource ButtonBackgroundPointerOver}"/>
        <Border x:Name="Hover" Background="{ThemeResource TextControlBackgroundPointerOver}"/>
        <Border x:Name="Focused" Background="{ThemeResource TextControlBackgroundFocused}"
                BorderBrush="{ThemeResource AccentFillColorDefaultBrush}"/>
      </Grid>)").as<Grid>();
    g_panel.root.Children().Append(resources);
    const auto rest = resources.FindName(L"Rest").as<Border>();
    const auto triggerHover = resources.FindName(L"TriggerHover").as<Border>();
    const auto hover = resources.FindName(L"Hover").as<Border>();
    const auto focused = resources.FindName(L"Focused").as<Border>();
    StorageFolder artifacts{nullptr};
    wchar_t directory[MAX_PATH]{};
    const auto length = GetEnvironmentVariableW(L"VPASTE_WINUI_ARTIFACT_DIR", directory, MAX_PATH);
    if (length) {
        winrt::check_hresult(length < MAX_PATH ? S_OK : E_INVALIDARG);
        artifacts = co_await StorageFolder::GetFolderFromPathAsync(directory);
    }
    const bool contrast = vpaste::winui::HighContrastEnabled();
    const auto originalTheme = g_themeMode;
    for (auto mode : {1, 2}) {
        stage = 3600;
        WindowProc(g_panel.window, kSetTheme, mode, 0);
        co_await NextNativeFrame();
        winrt::check_hresult(trigger.Visibility() == Visibility::Visible && field.Visibility() == Visibility::Collapsed &&
            trigger.ActualWidth() == 34 && trigger.ActualHeight() == 32 && centered(trigger) && alignedWithHeader(trigger) &&
            trigger.CornerRadius() == vpaste::winui::UniformRadius(16) &&
            trigger.BorderThickness() == vpaste::winui::UniformThickness(1) && trigger.UseSystemFocusVisuals() &&
            trigger.Background() == rest.Background() && !invisible(trigger.Background()) &&
            trigger.BorderBrush() == rest.BorderBrush() ? S_OK : E_FAIL);
        stage = 3601;
        winrt::check_hresult(VisualStateManager::GoToState(trigger, L"PointerOver", false) ? S_OK : E_FAIL);
        co_await NextNativeFrame();
        const auto buttonSurface = Media::VisualTreeHelper::GetChild(trigger, 0).as<ContentPresenter>();
        winrt::check_hresult(buttonSurface.Background() == triggerHover.Background() &&
            buttonSurface.BorderBrush() == rest.BorderBrush() &&
            trigger.Content().as<AnimatedIcon>().Foreground() == buttonSurface.Foreground() ? S_OK : E_FAIL);
        VisualStateManager::GoToState(trigger, L"Normal", false);
        if (artifacts) co_await CaptureNativeView(g_panel.header, artifacts,
            mode == 1 ? L"omnibar-collapsed-light-xaml.png" : L"omnibar-collapsed-dark-xaml.png");

        stage = 3602;
        if (mode == 1) invoke(trigger);
        else winrt::check_hresult(HandleMainKey({.key='F', .control=true}) ? S_OK : E_FAIL);
        co_await NextNativeFrame();
        const auto leadRect = bounds(lead, field);
        const auto editRect = bounds(editor, field);
        winrt::check_hresult(trigger.Visibility() == Visibility::Collapsed && field.Visibility() == Visibility::Visible &&
            field.ActualHeight() == 32 && field.CornerRadius() == vpaste::winui::UniformRadius(16) &&
            field.BorderThickness() == vpaste::winui::UniformThickness(2) && field.Background() == focused.Background() &&
            editor.FocusState() != FocusState::Unfocused && alignedWithHeader(field) &&
            lead.ActualWidth() == 28 && lead.ActualHeight() == 24 &&
            lead.CornerRadius() == vpaste::winui::UniformRadius(12) && centered(lead) && !lead.IsTabStop() &&
            !lead.AllowFocusOnInteraction() && MainInputArea(lead) == vpaste::winui::InputArea::Other &&
            leadRect.X == 4 && leadRect.Y == 4 && leadRect.X + leadRect.Width == editRect.X &&
            std::abs(editRect.Y + editRect.Height / 2 - field.ActualHeight() / 2) < 0.5 &&
            field.BorderBrush().as<Media::SolidColorBrush>().Color() ==
                (contrast ? lead.Background() : focused.BorderBrush()).as<Media::SolidColorBrush>().Color() &&
            !invisible(lead.Background()) && lead.Content().as<AnimatedIcon>().Foreground() ==
                Media::VisualTreeHelper::GetChild(lead, 0).as<ContentPresenter>().Foreground() ? S_OK : E_FAIL);

        stage = 3603;
        co_await NextNativeFrame();
        const auto templateRoot = Media::VisualTreeHelper::GetChild(editor, 0).as<FrameworkElement>();
        const auto chrome = templateRoot.FindName(L"BorderElement").as<Border>();
        const auto placeholder = templateRoot.FindName(L"PlaceholderTextContentPresenter").as<TextBlock>();
        const auto nativeStroke = chrome.BorderThickness();
        const auto placeholderRect = bounds(placeholder, editor);
        const auto textRoom = placeholder.ActualHeight() - placeholder.Padding().Top - placeholder.Padding().Bottom;
        TextBlock sampleLine;
        sampleLine.Text(placeholder.Text());
        sampleLine.FontFamily(placeholder.FontFamily());
        sampleLine.FontSize(placeholder.FontSize());
        sampleLine.Measure({1000, 1000});
        const auto lineHeight = sampleLine.DesiredSize().Height;
        const bool nativeEditorFits = invisible(chrome.Background()) && invisible(chrome.BorderBrush()) &&
            nativeStroke == vpaste::winui::UniformThickness(0) && textRoom + 1 >= lineHeight &&
            std::abs(placeholderRect.Y + placeholderRect.Height / 2 - editor.ActualHeight() / 2) < 1 &&
            !editor.PlaceholderText().empty() && editor.ContextFlyout() && !NativeControlOwnsKeys(editor);
        if (!nativeEditorFits) std::fprintf(stderr,
            "WinUI Omnibar editor: transparent=%d/%d stroke=%.0f,%.0f,%.0f,%.0f text=%.1f/%.1f placeholder=%.1f+%.1f in %.1f context=%d\n",
            invisible(chrome.Background()), invisible(chrome.BorderBrush()), nativeStroke.Left, nativeStroke.Top,
            nativeStroke.Right, nativeStroke.Bottom, lineHeight, textRoom, placeholderRect.Y, placeholderRect.Height,
            editor.ActualHeight(), static_cast<bool>(editor.ContextFlyout()));
        if (artifacts) co_await CaptureNativeView(g_panel.header, artifacts,
            mode == 1 ? L"omnibar-expanded-light-xaml.png" : L"omnibar-expanded-dark-xaml.png");
        winrt::check_hresult(nativeEditorFits ? S_OK : E_FAIL);

        stage = 3604;
        SetSearchText(L"fixture");
        g_searchTimer.Stop();
        winrt::check_hresult(g_panel.settings.Focus(FocusState::Programmatic) ? S_OK : E_FAIL);
        co_await NextNativeFrame();
        winrt::check_hresult(field.Visibility() == Visibility::Visible && field.Background() == rest.Background() &&
            field.BorderBrush() == rest.BorderBrush() && field.BorderThickness() == vpaste::winui::UniformThickness(1) &&
            bounds(lead, field) == leadRect && bounds(editor, field) == editRect ? S_OK : E_FAIL);
        stage = 3614;
        SetSearchPointerOver(true);
        winrt::check_hresult(field.Background() == hover.Background() &&
            field.BorderBrush() == rest.BorderBrush() ? S_OK : E_FAIL);
        const auto query = g_latestQueryId;
        invoke(lead);
        co_await NextNativeFrame();
        stage = 3615;
        winrt::check_hresult(SearchText() == L"fixture" && g_latestQueryId == query && !g_searchSubmitRequestId &&
            editor.FocusState() != FocusState::Unfocused && field.BorderThickness() == vpaste::winui::UniformThickness(2) &&
            bounds(lead, field) == leadRect && bounds(editor, field) == editRect ? S_OK : E_FAIL);
        SetSearchText(L"");
        g_searchTimer.Stop();
        winrt::check_hresult(HandleMainKey({.key=VK_ESCAPE}) ? S_OK : E_FAIL);
        co_await NextNativeFrame();
        winrt::check_hresult(field.Visibility() == Visibility::Collapsed && trigger.Visibility() == Visibility::Visible ? S_OK : E_FAIL);
    }
    stage = 3605;
    const auto originalWidth = g_panel.root.Width();
    g_panel.root.Width(520);
    ShowSearch();
    co_await NextNativeFrame();
    winrt::check_hresult(field.ActualWidth() == 120 && editor.ActualWidth() >= 64 && editor.ActualHeight() >= 28 &&
        bounds(lead, field).X + lead.ActualWidth() <= bounds(editor, field).X ? S_OK : E_FAIL);
    editor.Visibility(Visibility::Collapsed);
    g_panel.root.Width(originalWidth);
    UpdateSearchWidth();
    WindowProc(g_panel.window, kSetTheme, originalTheme, 0);
    std::uint32_t index = 0;
    if (g_panel.root.Children().IndexOf(resources, index)) g_panel.root.Children().RemoveAt(index);
    std::fprintf(stderr, "WinUI Omnibar: collapse, Ctrl+F, refocus, native editor, narrow layout, OS high contrast=%d\n", contrast);
}

winrt::Windows::Foundation::IAsyncAction TestHeaderToolbar(std::uint32_t &stage) {
    using namespace winrt::Microsoft::UI::Xaml;
    using namespace winrt::Microsoft::UI::Xaml::Controls;
    using namespace winrt::Windows::Data::Json;
    using namespace winrt::Windows::Storage;
    using vpaste::winui::HeaderButtonHeight;
    using vpaste::winui::HeaderButtonWidth;
    const auto &actions = *g_panel.appActions;
    const auto update = actions.UpdateButton();
    const auto settings = g_panel.settings;
    const auto queue = g_panel.queueOpen;
    const auto add = g_panel.addTag;
    const auto presenter = [](const Button &button) {
        return Media::VisualTreeHelper::GetChild(button, 0).as<ContentPresenter>();
    };
    const auto color = [](const Media::Brush &brush) { return brush.as<Media::SolidColorBrush>().Color(); };
    const auto goTo = [](const Button &button, const wchar_t *state) {
        winrt::check_hresult(VisualStateManager::GoToState(button, state, false) ? S_OK : E_FAIL);
    };
    const auto close = [](double value, double expected) { return std::abs(value - expected) < 1; };
    const auto layout = [&](const Button &button, double width) {
        const auto surface = presenter(button);
        const auto icon = button.Content().as<FrameworkElement>();
        const auto offset = icon.TransformToVisual(button).TransformPoint({0, 0});
        const auto position = button.TransformToVisual(g_panel.header).TransformPoint({0, 0});
        winrt::check_hresult(close(button.ActualWidth(), width) && close(button.ActualHeight(), HeaderButtonHeight) &&
            close(position.Y + button.ActualHeight() / 2, g_panel.header.ActualHeight() / 2) &&
            close(offset.X + icon.ActualWidth() / 2, button.ActualWidth() / 2) &&
            close(offset.Y + icon.ActualHeight() / 2, button.ActualHeight() / 2) &&
            surface.CornerRadius() == vpaste::winui::UniformRadius(4) &&
            surface.Padding() == vpaste::winui::UniformThickness(0) &&
            surface.BorderThickness() == vpaste::winui::UniformThickness(1) &&
            surface.BackgroundSizing() == BackgroundSizing::InnerBorderEdge && button.UseSystemFocusVisuals() &&
            !button.Shadow() ? S_OK : E_FAIL);
    };

    stage = 3500;
    co_await NextNativeFrame();
    layout(add, HeaderButtonWidth);
    winrt::check_hresult(add.Flyout().as<MenuFlyout>().Items().Size() == 2 &&
        !update.IsEnabled() && update.Visibility() == Visibility::Collapsed ? S_OK : E_FAIL);
    ApplyResponse(R"({"op":"appState","data":{"developerMode":true,"update":{"revision":1,"status":"ready",
        "portable":false,"source":"direct","availableVersion":"1.7.1"}}})");
    co_await NextNativeFrame();
    winrt::check_hresult(update.Visibility() == Visibility::Visible && update.IsEnabled() ? S_OK : E_FAIL);

    Button stock;
    vpaste::winui::ApplyStyle(stock, L"DefaultButtonStyle");
    stock.IsHitTestVisible(false);
    stock.IsTabStop(false);
    stock.Opacity(0);
    g_panel.root.Children().Append(stock);
    struct RemoveReference {
        Grid root;
        Button button;
        ~RemoveReference() {
            std::uint32_t index = 0;
            if (root.Children().IndexOf(button, index)) root.Children().RemoveAt(index);
        }
    } remove{g_panel.root, stock};
    StorageFolder artifacts{nullptr};
    wchar_t directory[MAX_PATH]{};
    const auto length = GetEnvironmentVariableW(L"VPASTE_WINUI_ARTIFACT_DIR", directory, MAX_PATH);
    if (length) {
        winrt::check_hresult(length < MAX_PATH ? S_OK : E_INVALIDARG);
        artifacts = co_await StorageFolder::GetFolderFromPathAsync(directory);
    }
    const auto tools = actions.DeveloperButtons();
    std::vector<Button> buttons{add, queue, settings, update, actions.ToolsButton()};
    buttons.insert(buttons.end(), tools.begin(), tools.end());
    const bool contrast = vpaste::winui::HighContrastEnabled();
    const auto originalTheme = g_themeMode;
    winrt::Windows::UI::Color lightInk{};
    for (auto mode : {1, 2}) {
        stage = 3501;
        WindowProc(g_panel.window, kSetTheme, mode, 0);
        co_await NextNativeFrame();
        for (const auto &button : buttons) {
            const bool guide = button == tools[0] || button == tools[1];
            layout(button, guide ? button.Width() : HeaderButtonWidth);
            goTo(button, L"Normal");
            const auto surface = presenter(button);
            winrt::check_hresult(color(surface.Background()).A == 0 && color(surface.BorderBrush()).A == 0 &&
                !Automation::AutomationProperties::GetName(button).empty() && ToolTipService::GetToolTip(button) ? S_OK : E_FAIL);
        }
        const auto normalInk = color(presenter(settings).Foreground());
        const auto queueInk = queue.Content().as<FontIcon>();
        const auto settingsIcon = ReadAnimatedIcon(settings);
        const auto updateInk = color(presenter(update).Foreground());
        const auto updateHost = update.Content().as<Grid>();
        PathIcon updateGlyph{nullptr};
        InfoBadge updateBadge{nullptr};
        for (const auto &child : updateHost.Children()) {
            if (const auto icon = child.try_as<PathIcon>(); icon && icon.Name() == L"UpdateActionGlyph") updateGlyph = icon;
            if (const auto badge = child.try_as<InfoBadge>(); badge && badge.Name() == L"UpdateReadyBadge") updateBadge = badge;
        }
        winrt::check_hresult(updateGlyph && updateBadge &&
            color(settingsIcon.Foreground()) == normalInk &&
            color(queueInk.Foreground()) == normalInk && close(queueInk.ActualHeight(), settingsIcon.ActualHeight()) &&
            color(updateGlyph.Foreground()) == updateInk && updateBadge.Visibility() == Visibility::Visible &&
            (contrast || normalInk != updateInk) ? S_OK : E_FAIL);
        if (mode == 1) lightInk = normalInk;
        else winrt::check_hresult(contrast || lightInk != normalInk ? S_OK : E_FAIL);
        if (artifacts) {
            goTo(add, L"PointerOver");
            co_await CaptureNativeView(g_panel.header, artifacts, mode == 1 ? L"header-hover-light.png" : L"header-hover-dark.png");
        }
        stage = 3502;
        for (auto state : {L"PointerOver", L"Pressed"}) {
            goTo(stock, state);
            for (const auto &button : buttons) goTo(button, state);
            co_await NextNativeFrame();
            const auto reference = presenter(stock);
            winrt::check_hresult(contrast || state != std::wstring_view{L"PointerOver"} ||
                reference.BorderBrush().try_as<Media::LinearGradientBrush>() ? S_OK : E_FAIL);
            for (const auto &button : buttons) {
                const auto surface = presenter(button);
                winrt::check_hresult(surface.Background() == reference.Background() &&
                    surface.BorderBrush() == reference.BorderBrush() && surface.BackgroundTransition() ? S_OK : E_FAIL);
            }
        }

        stage = 3503;
        stock.IsEnabled(false);
        for (const auto &button : buttons) button.IsEnabled(false);
        co_await NextNativeFrame();
        const auto disabledInk = color(presenter(stock).Foreground());
        for (const auto &button : buttons) {
            const auto surface = presenter(button);
            winrt::check_hresult(color(surface.Background()).A == 0 && color(surface.BorderBrush()).A == 0 &&
                color(surface.Foreground()) == disabledInk ? S_OK : E_FAIL);
            if (const auto icon = button == settings ? settingsIcon.as<IconElement>() : button.Content().try_as<IconElement>())
                winrt::check_hresult(color(icon.Foreground()) == disabledInk ? S_OK : E_FAIL);
            button.IsEnabled(true);
        }
        stock.IsEnabled(true);

        stage = 3504;
        SetQueueViewActive(true);
        co_await NextNativeFrame();
        layout(queue, HeaderButtonWidth);
        goTo(queue, L"Normal");
        winrt::check_hresult(queue.Style() == Application::Current().Resources().Lookup(winrt::box_value(L"AccentButtonStyle")).as<Style>() &&
            color(presenter(queue).Background()).A > 0 &&
            color(queue.Content().as<FontIcon>().Foreground()) == color(presenter(queue).Foreground()) ? S_OK : E_FAIL);
        if (artifacts) co_await CaptureNativeView(g_panel.header, artifacts,
            mode == 1 ? L"header-active-light.png" : L"header-active-dark.png");
        vpaste::winui::ApplyStyle(stock, L"AccentButtonStyle");
        co_await NextNativeFrame();
        for (auto state : {L"PointerOver", L"Pressed"}) {
            goTo(stock, state);
            goTo(queue, state);
            co_await NextNativeFrame();
            winrt::check_hresult(presenter(queue).Background() == presenter(stock).Background() &&
                presenter(queue).BorderBrush() == presenter(stock).BorderBrush() ? S_OK : E_FAIL);
        }
        stock.IsEnabled(false);
        queue.IsEnabled(false);
        co_await NextNativeFrame();
        winrt::check_hresult(color(presenter(queue).Background()).A == 0 && color(presenter(queue).BorderBrush()).A == 0 &&
            color(presenter(queue).Foreground()) == color(presenter(stock).Foreground()) ? S_OK : E_FAIL);
        stock.IsEnabled(true);
        queue.IsEnabled(true);
        vpaste::winui::ApplyStyle(stock, L"DefaultButtonStyle");
        SetQueueViewActive(false);
        co_await NextNativeFrame();
        goTo(queue, L"Normal");
        winrt::check_hresult(color(presenter(queue).Background()).A == 0 && color(presenter(queue).BorderBrush()).A == 0 &&
            color(queue.Content().as<FontIcon>().Foreground()) == normalInk ? S_OK : E_FAIL);
    }
    stage = 3505;
    ApplyResponse(R"({"op":"updateStateChanged","data":{"revision":2,"status":"installing",
        "portable":false,"source":"direct","availableVersion":"1.7.1"}})");
    co_await NextNativeFrame();
    const auto installing = presenter(update);
    winrt::check_hresult(update.Visibility() == Visibility::Visible && !update.IsEnabled() &&
        color(installing.Background()).A == 0 && color(installing.BorderBrush()).A == 0 ? S_OK : E_FAIL);
    ApplyResponse(R"({"op":"appState","data":{"developerMode":false,"update":{"revision":3,"status":"disabled","portable":false}}})");
    WindowProc(g_panel.window, kSetTheme, originalTheme, 0);
    std::fprintf(stderr, "WinUI header: 32x30, native states in light/dark, OS high contrast=%d\n", contrast);
}

// Read the actual composed line. RenderTargetBitmap omits hand-in visuals.
winrt::Windows::Foundation::IAsyncOperation<winrt::Windows::Foundation::Rect> ReadIndicatorFrame(HWND window) {
    co_await NextNativeFrame();
    co_await winrt::Microsoft::UI::Xaml::Media::CompositionTarget::GetCompositorForCurrentThread().RequestCommitAsync();
    co_await winrt::resume_background();
    DwmFlush();
    RECT bounds{};
    winrt::check_bool(GetWindowRect(window, &bounds));
    const auto width = bounds.right - bounds.left;
    const auto height = bounds.bottom - bounds.top;
    struct CaptureBitmap {
        HDC dc = CreateCompatibleDC(nullptr);
        HBITMAP bitmap = nullptr;
        HGDIOBJ previous = nullptr;
        ~CaptureBitmap() {
            if (previous) SelectObject(dc, previous);
            if (bitmap) DeleteObject(bitmap);
            if (dc) DeleteDC(dc);
        }
    } capture;
    winrt::check_bool(capture.dc != nullptr);
    BITMAPINFO info{};
    info.bmiHeader.biSize = sizeof(BITMAPINFOHEADER);
    info.bmiHeader.biWidth = width;
    info.bmiHeader.biHeight = -height;
    info.bmiHeader.biPlanes = 1;
    info.bmiHeader.biBitCount = 32;
    void *bits = nullptr;
    capture.bitmap = CreateDIBSection(capture.dc, &info, DIB_RGB_COLORS, &bits, nullptr, 0);
    winrt::check_bool(capture.bitmap != nullptr);
    capture.previous = SelectObject(capture.dc, capture.bitmap);
    winrt::check_bool(PrintWindow(window, capture.dc, 2 /* PW_RENDERFULLCONTENT */));
    const auto pixels = static_cast<const std::uint32_t *>(bits);
    long left = width, right = -1, top = height, bottom = -1;
    for (long y = 0; y < height; ++y) for (long x = 0; x < width; ++x) {
        if ((pixels[y * width + x] & 0xffffff) != 0xf417e0) continue;
        left = std::min(left, x); right = std::max(right, x);
        top = std::min(top, y); bottom = std::max(bottom, y);
    }
    winrt::check_hresult(right > left && bottom >= top ? S_OK : E_FAIL);
    co_return winrt::Windows::Foundation::Rect{static_cast<float>(left), static_cast<float>(top),
        static_cast<float>(right - left + 1), static_cast<float>(bottom - top + 1)};
}

winrt::Windows::Foundation::IAsyncAction TestGalleryTabIndicator(std::uint32_t &stage) {
    using namespace winrt::Microsoft::UI::Xaml;
    using namespace winrt::Microsoft::UI::Xaml::Controls;
    using namespace winrt::Windows::Foundation;
    stage = 3700;
    Border host;
    host.Width(420);
    host.HorizontalAlignment(HorizontalAlignment::Left);
    host.IsHitTestVisible(false);
    Grid::SetColumnSpan(host, 3);
    g_panel.header.Children().Append(host);
    struct RemoveHost {
        Border host;
        ~RemoveHost() {
            const auto children = g_panel.header.Children();
            std::uint32_t index = 0;
            if (children.IndexOf(host, index)) children.RemoveAt(index);
        }
    } remove{host};
    co_await AwaitNativeLoaded(host);
    vpaste::winui::TabIndicator indicator(host);
    constexpr winrt::Windows::UI::Color ink{255, 0xf4, 0x17, 0xe0};
    constexpr Rect left{16, 0, 64, 32}, right{90, 0, 84, 32}, farTab{302, 0, 70, 32};
    const auto closeEnough = [](float a, float b) { return std::abs(a - b) <= 2; };
    const auto end = [](Rect const &frame) { return frame.X + frame.Width; };
    const auto sample = [&](float progress) -> IAsyncOperation<Rect> {
        const auto controller = indicator.TestTrack().TryGetAnimationController(L"Edges");
        winrt::check_hresult(controller ? S_OK : E_FAIL);
        controller.Pause();
        controller.Progress(progress);
        co_return co_await ReadIndicatorFrame(g_panel.window);
    };

    indicator.Move(left, ink, false);
    const auto leftRest = co_await ReadIndicatorFrame(g_panel.window);
    const auto scale = static_cast<float>(host.XamlRoot().RasterizationScale() * g_dockedLayout.panelScale);
    stage = 3701;
    indicator.Move(right, ink, true, true);
    const auto rightStretch = co_await sample(0.333f);
    const auto rightContract = co_await sample(0.6f);
    const auto rightRest = co_await sample(1);
    std::fprintf(stderr, "WinUI indicator rightward frames: start=%.0f+%.0f stretch=%.0f+%.0f contract=%.0f+%.0f end=%.0f+%.0f\n",
        leftRest.X, leftRest.Width, rightStretch.X, rightStretch.Width, rightContract.X, rightContract.Width, rightRest.X, rightRest.Width);
    winrt::check_hresult(rightStretch.Width > std::max(leftRest.Width, rightRest.Width) &&
        rightContract.Width < rightStretch.Width && closeEnough(end(rightStretch), end(rightContract)) &&
        closeEnough(end(rightStretch), end(rightRest)) && closeEnough(rightRest.X - leftRest.X, (right.X - left.X) * scale) &&
        closeEnough(rightRest.Width, (right.Width - 20) * scale) ? S_OK : E_FAIL);

    stage = 3702;
    indicator.Move(left, ink, true, true);
    const auto leftStretch = co_await sample(0.333f);
    const auto leftEnd = co_await sample(1);
    winrt::check_hresult(closeEnough(leftStretch.Width, rightStretch.Width) && closeEnough(leftStretch.X, leftRest.X) &&
        closeEnough(leftEnd.X, leftRest.X) && closeEnough(leftEnd.Width, leftRest.Width) ? S_OK : E_FAIL);

    stage = 3703;
    indicator.Move(farTab, ink, true, true);
    const auto farStretch = co_await sample(0.333f);
    winrt::check_hresult(farStretch.Width <= (farTab.Width - 20 + 56) * scale + 2 ? S_OK : E_FAIL);
    indicator.Move(right, ink, true, true);
    const auto takenOver = co_await sample(0);
    winrt::check_hresult(closeEnough(farStretch.X, takenOver.X) && closeEnough(farStretch.Width, takenOver.Width) ? S_OK : E_FAIL);
    const auto reversed = co_await sample(0.23f);
    indicator.Move(left, ink, true, true);
    const auto reversedAgain = co_await sample(0);
    winrt::check_hresult(closeEnough(reversed.X, reversedAgain.X) && closeEnough(reversed.Width, reversedAgain.Width) ? S_OK : E_FAIL);

    stage = 3704;
    constexpr Rect scrolled{-1, 0, 64, 32};
    indicator.Move(scrolled, ink, false, true, 17);
    const auto afterScroll = co_await sample(0);
    winrt::check_hresult(closeEnough(reversedAgain.X - afterScroll.X, 17 * scale) &&
        closeEnough(afterScroll.Width, reversedAgain.Width) ? S_OK : E_FAIL);
    indicator.Move(left, ink, true, false);
    const auto reduced = co_await ReadIndicatorFrame(g_panel.window);
    const auto geometry = indicator.TestGeometry();
    winrt::check_hresult(!indicator.TestTrack() && indicator.Target() == left && geometry.Offset().x == 26 &&
        geometry.Size().x == 44 && closeEnough(reduced.X, leftRest.X) && closeEnough(reduced.Width, leftRest.Width) ? S_OK : E_FAIL);
    std::fprintf(stderr, "WinUI tab indicator raster: left=%.0f right=%.0f stretch L/R=%.0f/%.0f far=%.0f retarget=%.0f/%.0f\n",
        leftRest.Width, rightRest.Width, leftStretch.Width, rightStretch.Width, farStretch.Width,
        farStretch.Width, takenOver.Width);

    stage = 3705;
    indicator.Hide();
    const auto stockBrush = g_panel.tabIndicatorHost.BorderBrush();
    g_panel.tabIndicatorHost.BorderBrush(Media::SolidColorBrush{ink});
    const winrt::apartment_context ui;
    g_panel.filter.SelectedItem(g_panel.filter.Items().GetAt(0));
    SyncTabIndicator();
    const auto first = co_await ReadIndicatorFrame(g_panel.window);
    g_panel.filter.SelectedItem(g_panel.filter.Items().GetAt(1));
    co_await winrt::resume_after(std::chrono::milliseconds(550));
    co_await ui;
    const auto second = co_await ReadIndicatorFrame(g_panel.window);
    g_panel.tabIndicatorHost.BorderBrush(stockBrush);
    SyncTabIndicator();
    winrt::check_hresult(second.X > end(first) ? S_OK : E_FAIL);
    std::fprintf(stderr, "WinUI real selector final frames: first=%.0f+%.0f second=%.0f+%.0f\n",
        first.X, first.Width, second.X, second.Width);
}

winrt::Windows::Foundation::IAsyncAction TestGalleryIcons(std::uint32_t &stage, const std::vector<std::string> &requests) {
    using namespace winrt::Microsoft::UI::Xaml;
    using namespace winrt::Microsoft::UI::Xaml::Controls;
    using namespace winrt::Windows::Data::Json;
    using vpaste::winui::IconInteraction;
    using vpaste::winui::AnimatedIconHover;
    using winrt::Microsoft::UI::Composition::Vector3KeyFrameAnimation;
    const auto compositor = Media::CompositionTarget::GetCompositorForCurrentThread();
    const auto key = winrt::box_value(vpaste::winui::IconScaleResource);
    const auto confirmIcon = [&](Button const &button, std::wstring_view expected, Symbol symbol, AnimatedIconHover hover) {
        const auto icon = ReadAnimatedIcon(button);
        const auto host = button.Content().try_as<Grid>();
        const auto fallback = icon.FallbackIconSource().as<FontIconSource>();
        winrt::Windows::Foundation::IInspectable diagnostics;
        const auto source = icon.Source();
        winrt::check_hresult((expected.empty() || winrt::get_class_name(source) == winrt::hstring{expected}) && source.Markers().Size() > 0 &&
            source.TryCreateAnimatedVisual(compositor, diagnostics) && fallback.FontSize() == 16 &&
            fallback.Glyph() == winrt::hstring{std::wstring(1, static_cast<wchar_t>(symbol))} &&
            icon.Foreground().try_as<Media::SolidColorBrush>() && !icon.IsHitTestVisible() &&
            !Automation::AutomationProperties::GetName(button).empty() && ToolTipService::GetToolTip(button) ? S_OK : E_FAIL);
        const auto over = hover == AnimatedIconHover::Scale ? L"Normal" : L"PointerOver";
        vpaste::winui::SetAnimatedIconInteraction(icon, IconInteraction::PointerOver, host, true);
        winrt::check_hresult(AnimatedIcon::GetState(icon) == over ? S_OK : E_FAIL);
        if (hover == AnimatedIconHover::Scale) {
            const auto animation = host.Resources().Lookup(key).as<Vector3KeyFrameAnimation>();
            const auto markers = source.Markers();
            winrt::check_hresult(animation.Target() == L"Scale" && animation.KeyFrameCount() == 3 &&
                animation.Duration() == std::chrono::milliseconds(180) &&
                markers.Lookup(L"NormalToPressed_End") != markers.Lookup(L"NormalToPressed_Start") &&
                markers.Lookup(L"PressedToNormal_End") != markers.Lookup(L"PressedToNormal_Start") &&
                host.Width() == icon.Width() && host.Height() == icon.Height() && !host.IsHitTestVisible() &&
                OwnsNativePointer(button, true, button.XamlRoot().Content()) ? S_OK : E_FAIL);
        } else {
            winrt::check_hresult(!host && !icon.Resources().HasKey(key) ? S_OK : E_FAIL);
        }
        vpaste::winui::SetAnimatedIconInteraction(icon, IconInteraction::Pressed, host, true);
        winrt::check_hresult(AnimatedIcon::GetState(icon) == L"Pressed" ? S_OK : E_FAIL);
        vpaste::winui::SetAnimatedIconInteraction(icon, IconInteraction::ReleasedOver, host, true);
        winrt::check_hresult(AnimatedIcon::GetState(icon) == over ? S_OK : E_FAIL);
        vpaste::winui::SetAnimatedIconInteraction(icon, IconInteraction::Pressed, host, true);
        vpaste::winui::SetAnimatedIconInteraction(icon, IconInteraction::Normal, host, true);
        winrt::check_hresult(AnimatedIcon::GetState(icon) == L"Normal" ? S_OK : E_FAIL);
        for (const auto interaction : {IconInteraction::PointerOver, IconInteraction::Pressed}) {
            vpaste::winui::SetAnimatedIconInteraction(icon, interaction, host, true);
            vpaste::winui::SetAnimatedIconInteraction(icon, interaction, host, false);
            winrt::check_hresult(AnimatedIcon::GetState(icon) == L"Normal" &&
                (!host || (!host.Resources().HasKey(key) && host.Scale().x == 1 && host.Scale().y == 1)) ? S_OK : E_FAIL);
        }
    };
    stage = 3710;
    WindowProc(g_panel.window, kSetLanguage, true, 0);
    co_await NextNativeFrame();
    confirmIcon(g_panel.settings, winrt::name_of<AnimatedVisuals::AnimatedSettingsVisualSource>(), Symbol::Setting, AnimatedIconHover::Scale);
    confirmIcon(g_panel.searchButton, winrt::name_of<AnimatedVisuals::AnimatedFindVisualSource>(), Symbol::Find, AnimatedIconHover::Official);
    ShowSearch();
    co_await NextNativeFrame();
    confirmIcon(g_panel.searchLead, winrt::name_of<AnimatedVisuals::AnimatedFindVisualSource>(), Symbol::Find, AnimatedIconHover::Official);
    g_panel.search.Visibility(Visibility::Collapsed);

    stage = 3711;
    SetTagManagerActive(true);
    g_panel.tagManager->SetTags(JsonArray::Parse(LR"([{"id":1,"name":"Motion test"}])"));
    const auto tags = g_panel.tagManager->Root();
    co_await AwaitNativeLoaded(tags);
    co_await NextNativeFrame();
    const std::function<Button(DependencyObject const &, winrt::hstring const &)> findButton =
        [&](DependencyObject const &element, winrt::hstring const &name) -> Button {
            if (const auto button = element.try_as<Button>(); button &&
                Automation::AutomationProperties::GetName(button) == name) return button;
            for (int i = 0; i < Media::VisualTreeHelper::GetChildrenCount(element); ++i) {
                if (const auto match = findButton(Media::VisualTreeHelper::GetChild(element, i), name)) return match;
            }
            return nullptr;
        };
    const auto back = findButton(tags, L"Back to clipboard");
    const auto rename = findButton(tags, L"Rename tag");
    winrt::check_hresult(back && rename ? S_OK : E_FAIL);
    confirmIcon(back, winrt::name_of<AnimatedVisuals::AnimatedBackVisualSource>(), Symbol::Back, AnimatedIconHover::Scale);
    CheckIconScale(rename, tags.XamlRoot().Content(), rename.Content().as<IconElement>());
    using namespace Automation;
    const auto invoke = [](Button const &button) {
        Peers::FrameworkElementAutomationPeer::CreatePeerForElement(button)
            .GetPattern(Peers::PatternInterface::Invoke).as<Provider::IInvokeProvider>().Invoke();
    };
    invoke(rename);
    co_await NextNativeFrame();
    const auto save = findButton(tags, L"Save tag name");
    const auto cancel = findButton(tags, L"Cancel rename");
    winrt::check_hresult(save && cancel ? S_OK : E_FAIL);
    const auto saveMarkers = ReadAnimatedIcon(save).Source().Markers();
    const auto acceptMarkers = AnimatedVisuals::AnimatedAcceptVisualSource{}.Markers();
    const auto normal = acceptMarkers.Lookup(L"NormalOnToPressedOn_Start");
    const auto pressed = acceptMarkers.Lookup(L"NormalOnToPressedOn_End");
    winrt::check_hresult(saveMarkers.Lookup(L"NormalToPressed_Start") == normal &&
        saveMarkers.Lookup(L"NormalToPressed_End") == pressed && saveMarkers.Lookup(L"PressedToNormal_Start") == pressed &&
        saveMarkers.Lookup(L"PressedToNormal_End") == normal ? S_OK : E_FAIL);
    confirmIcon(save, {}, Symbol::Accept, AnimatedIconHover::Scale);
    CheckIconScale(cancel, tags.XamlRoot().Content(), cancel.Content().as<IconElement>());
    invoke(cancel);
    co_await NextNativeFrame();
    winrt::check_hresult(findButton(tags, L"Rename tag") && !findButton(tags, L"Save tag name") ? S_OK : E_FAIL);
    SetTagManagerActive(false);
    co_await NextNativeFrame();

    stage = 3712;
    g_panel.undoDelete.Visibility(Visibility::Visible);
    g_panel.undoDelete.IsEnabled(true);
    co_await NextNativeFrame();
    for (const auto &button : {g_panel.addTag, g_panel.undoDelete, g_panel.queueOpen})
        CheckIconScale(button, g_panel.root, button.Content().as<IconElement>());
    UpdateHistoryRemovalUndo();

    stage = 3713;
    SetQueueViewActive(true);
    auto data = JsonObject::Parse(LR"({"revision":1,"active":true,"items":[{"hash":"motion-a"},{"hash":"motion-b"}],"removalUndo":1,"undoHash":"pasted"})");
    data.Insert(L"undoExpiresAt", JsonValue::CreateNumberValue(static_cast<double>(
        std::chrono::duration_cast<std::chrono::milliseconds>(std::chrono::system_clock::now().time_since_epoch()).count() + 60'000)));
    g_panel.queueView->SetState(data);
    const auto queue = g_panel.queueView->Root().as<Grid>();
    co_await AwaitNativeLoaded(queue);
    co_await NextNativeFrame();
    const auto root = queue.XamlRoot().Content();
    const auto header = queue.Children().GetAt(0).as<Grid>();
    const auto close = header.Children().GetAt(1).as<Button>();
    CheckIconScale(close, root, close.Content().as<IconElement>());
    for (const auto &command : header.Children().GetAt(2).as<StackPanel>().Children()) {
        const auto button = command.as<Button>();
        CheckIconScale(button, root, button.Content().as<IconElement>());
    }
    const auto toast = queue.Children().GetAt(4).as<Border>();
    const auto undo = toast.Child().as<StackPanel>().Children().GetAt(1).as<Button>();
    CheckIconScale(undo, root, undo.Content().as<StackPanel>().Children().GetAt(0).as<IconElement>());
    CheckIconScale(g_panel.cancelSelection, g_panel.root, g_panel.cancelSelection.Content().as<IconElement>());
    SetQueueViewActive(false);

    stage = 3714;
    RequestHistory();
    auto reply = JsonObject::Parse(LR"({"op":"query","data":{"items":[
        {"hash":"motion-favorite","itemType":"Text","favorite":true,"previewText":"Icon motion"},
        {"hash":"motion-retry","itemType":"Image","previewText":"Retry motion"}
    ]}})");
    reply.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(g_latestHistoryRequestId)));
    ApplyResponse(winrt::to_string(reply.Stringify()));
    co_await AwaitHistoryOffset(0);
    const auto favoriteCard = FindCard(L"motion-favorite");
    const auto retryCard = FindCard(L"motion-retry");
    winrt::check_hresult(favoriteCard && retryCard ? S_OK : E_FAIL);
    favoriteCard->pointerOver = true;
    UpdatePinButtonVisibility(*favoriteCard);
    SetCardDetailState(*retryCard, CardDetailState::Failed);
    co_await NextNativeFrame();
    for (const auto &button : {favoriteCard->favoriteButton, favoriteCard->pinButton, retryCard->retryDetails}) {
        const bool isPin = button == favoriteCard->pinButton;
        const bool isFavorite = button == favoriteCard->favoriteButton;
        winrt::check_hresult(IsCardAction(button) && IsCardAction(button.Content()) ? S_OK : E_FAIL);
        if (isPin) {
            // 置顶按钮保留 CornerRadius(12) 圆形轮廓，采用圆形内侧采样校验中心与上下命中区域，避免四角圆角外误报。
            winrt::check_hresult(CheckCardActionInnerHits(button, g_panel.root) ? S_OK : E_FAIL);
        }
        CheckIconScale(button, g_panel.root, button.Content().as<IconElement>(), !isPin);
        const auto previous = requests.size();
        invoke(button);
        co_await NextNativeFrame();
        const winrt::hstring expectedOp = isFavorite ? L"favorite" : (isPin ? L"pin" : L"card");
        const winrt::hstring expectedHash = (isFavorite || isPin) ? L"motion-favorite" : L"motion-retry";
        winrt::check_hresult(std::any_of(requests.begin() + previous, requests.end(), [&](const auto &bytes) {
            const auto request = JsonObject::Parse(winrt::to_hstring(bytes));
            return request.GetNamedString(L"op") == expectedOp &&
                request.GetNamedString(L"hash", L"") == expectedHash;
        }) ? S_OK : E_FAIL);
    }
    g_pendingPinSelection.reset();
    g_pendingPinBounce.reset();
    g_pendingFavoriteBounce.reset();
    std::fprintf(stderr, "WinUI Gallery icons: shared hover scaling, official press and search, reduced motion and card hit targets\n");
}

// Batch 1 综合原生 XAML 探针：覆盖标签右键菜单、+ 下拉菜单、边缘渐隐遮罩、更新 InfoBadge、
// 搜索展开/收起、多选底栏与 InfoBar 上浮渐入、卡片悬停高亮边框与收藏星标弹性微弹、场景化空状态、
// 以及系统托盘菜单，并按需导出 Light/Dark 双主题实机渲染截图。
winrt::Windows::Foundation::IAsyncAction CheckBatch1Polish(
    const std::vector<std::string> &requests, std::uint32_t &stage) {
    using namespace winrt::Microsoft::UI::Xaml;
    using namespace winrt::Microsoft::UI::Xaml::Controls;
    using namespace winrt::Windows::Data::Json;
    using namespace winrt::Windows::Storage;
    const auto require = [](bool condition) { winrt::check_hresult(condition ? S_OK : E_FAIL); };
    const bool contrast = vpaste::winui::HighContrastEnabled();

    StorageFolder artifacts{nullptr};
    wchar_t artifactDir[MAX_PATH]{};
    const auto dirLen = GetEnvironmentVariableW(L"VPASTE_WINUI_BATCH1_ARTIFACT_DIR", artifactDir, MAX_PATH);
    if (dirLen) {
        require(dirLen < MAX_PATH);
        artifacts = co_await StorageFolder::GetFolderFromPathAsync(artifactDir);
    }

    // 3800: 准备多自定义筛选标签与丰富历史卡片，覆盖横向滚动溢出与多卡片交互。
    stage = 3800;
    WindowProc(g_panel.window, kSetLanguage, false, 0);
    ApplyResponse(R"({"op":"appState","data":{"developerMode":false,"update":{"revision":10,"status":"ready","portable":false,"source":"direct","availableVersion":"2.0.1"}}})");
    g_tagIds = {101, 102, 103};
    g_tagNames = {L"工作常用", L"代码片段", L"设计素材"};
    RebuildTagFilter();
    ApplyFilters(JsonArray::Parse(LR"([
        {"id":"b1-f1","name":"产品文案","filter":{}},
        {"id":"b1-f2","name":"接口文档","filter":{}},
        {"id":"b1-f3","name":"常用链接与指令","filter":{}},
        {"id":"b1-f4","name":"视觉配色参考","filter":{}},
        {"id":"b1-f5","name":"项目交付清单","filter":{}}
    ])"));
    RequestHistory();
    auto reply = JsonObject::Parse(LR"({"op":"query","data":{"items":[
        {"id":1,"hash":"b1-fav","itemType":"Text","favorite":true,"previewText":"已收藏的重点剪贴项：WinUI 3 原生体验与微交互打磨验收样本","appSource":"VS Code","time":1764800000000,"tags":[{"id":101,"name":"工作常用"}]},
        {"id":2,"hash":"b1-hover","itemType":"Link","favorite":false,"previewText":"https://vpaste.app/docs/winui-polish","appSource":"Edge","time":1764799900000,"tags":[]},
        {"id":3,"hash":"b1-color","itemType":"Color","favorite":false,"previewText":"#2F6FED","appSource":"Figma","time":1764799800000,"tags":[{"id":103,"name":"设计素材"}]},
        {"id":4,"hash":"b1-plain","itemType":"Text","favorite":false,"previewText":"普通文本卡片样本，用于验证深浅色卡片悬停 1px 高亮边框过渡与阴影层次。","appSource":"Notepad","time":1764799700000,"tags":[]}
    ],"hasMore":false}})");
    reply.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(g_latestHistoryRequestId)));
    ApplyResponse(winrt::to_string(reply.Stringify()));
    co_await NextNativeFrame();
    co_await NextNativeFrame();

    // 3801: 校验标签右键菜单与 + 下拉菜单样式、Fluent 双层图标与保护标志。
    stage = 3801;
    const auto addMenu = g_panel.addTag.Flyout().as<MenuFlyout>();
    const auto compactPresenter = Application::Current().Resources()
        .Lookup(winrt::box_value(L"VPaste.CompactMenuPresenter")).as<Style>();
    require(addMenu.MenuFlyoutPresenterStyle() == compactPresenter && addMenu.Items().Size() == 2);
    for (std::uint32_t i = 0; i < 2; ++i) {
        const auto item = addMenu.Items().GetAt(i).as<MenuFlyoutItem>();
        require(CardCommandIconLayer(item, L"CardIconBase") != nullptr &&
            CardCommandIconLayer(item, L"CardIconAccent") != nullptr);
    }
    const auto sampleTab = DynamicTab(L"b1-f1");
    const auto tabMenu = DynamicTabMenu(sampleTab);
    require(tabMenu && tabMenu.MenuFlyoutPresenterStyle() == compactPresenter &&
        tabMenu.ShouldConstrainToRootBounds() &&
        tabMenu.Items().Size() == 3 &&
        tabMenu.Items().GetAt(1).try_as<MenuFlyoutSeparator>() &&
        CardCommandIconLayer(tabMenu.Items().GetAt(0).as<MenuFlyoutItem>(), L"CardIconBase") != nullptr &&
        CardCommandIconLayer(tabMenu.Items().GetAt(0).as<MenuFlyoutItem>(), L"CardIconAccent") != nullptr &&
        CardCommandIconLayer(tabMenu.Items().GetAt(2).as<MenuFlyoutItem>(), L"CardIconBase") != nullptr &&
        CardCommandIconLayer(tabMenu.Items().GetAt(2).as<MenuFlyoutItem>(), L"CardIconAccent") != nullptr);

    // 3802: 校验标签栏横向溢出左右边缘渐隐遮罩。
    stage = 3802;
    const double originalRootWidth = g_panel.root.Width();
    g_panel.root.Width(760);
    g_panel.root.UpdateLayout();
    co_await NextNativeFrame();
    UpdateFilterEdgeFades();
    const double scrollable = g_panel.filterScroll.ScrollableWidth();
    require(scrollable > 20.0 && !g_panel.filterFadeLeft.IsHitTestVisible() && !g_panel.filterFadeRight.IsHitTestVisible());
    if (!contrast) {
        require(g_panel.filterFadeLeft.Visibility() == Visibility::Collapsed &&
            g_panel.filterFadeRight.Visibility() == Visibility::Visible);
        g_panel.filterScroll.ChangeView(winrt::box_value(std::min(48.0, scrollable / 2.0)).as<winrt::Windows::Foundation::IReference<double>>(),
            nullptr, nullptr, true);
        co_await NextNativeFrame();
        UpdateFilterEdgeFades();
        require(g_panel.filterFadeLeft.Visibility() == Visibility::Visible &&
            g_panel.filterFadeRight.Visibility() == Visibility::Visible);
    }
    g_panel.root.Width(originalRootWidth);
    g_panel.root.UpdateLayout();
    co_await NextNativeFrame();

    // 3803: 校验顶栏更新按钮位置（设置右侧）、Fluent 图标与原生 InfoBadge。
    stage = 3803;
    std::uint32_t settingsIndex = 0, updateIndex = 0;
    require(g_panel.commands.Children().IndexOf(g_panel.settings, settingsIndex) &&
        g_panel.commands.Children().IndexOf(g_panel.appActions->UpdateButton(), updateIndex) &&
        updateIndex == settingsIndex + 1);
    const auto updateHost = g_panel.appActions->UpdateButton().Content().as<Grid>();
    PathIcon updateGlyph{nullptr};
    InfoBadge updateBadge{nullptr};
    for (const auto &child : updateHost.Children()) {
        if (const auto icon = child.try_as<PathIcon>(); icon && icon.Name() == L"UpdateActionGlyph") updateGlyph = icon;
        if (const auto badge = child.try_as<InfoBadge>(); badge && badge.Name() == L"UpdateReadyBadge") updateBadge = badge;
    }
    require(updateGlyph != nullptr && updateBadge != nullptr && updateBadge.Visibility() == Visibility::Visible);

    // 3804: 校验卡片悬停 1px 高亮边框过渡、未收藏星标悬停显隐与收藏弹性微弹。
    stage = 3804;
    auto *hoverCard = FindCard(L"b1-hover");
    require(hoverCard && hoverCard->hoverBorder && hoverCard->favoriteButton.Visibility() == Visibility::Collapsed);
    hoverCard->pointerOver = true;
    UpdateCardHoverVisual(*hoverCard, contrast, false);
    UpdateFavoriteButtonVisibility(*hoverCard);
    UpdatePinButtonVisibility(*hoverCard);
    co_await NextNativeFrame();
    require(hoverCard->favoriteButton.Visibility() == Visibility::Visible &&
        (contrast || hoverCard->hoverBorder.Opacity() > 0.9));
    const auto beforeFav = requests.size();
    TriggerFavoriteChange(CardTarget{L"b1-hover", hoverCard->recordId}, true);
    require(requests.size() > beforeFav && hoverCard->favorite &&
        hoverCard->favoriteButton.Content().as<FontIcon>().Glyph() == L"\uE735");
    if (vpaste::winui::NativeAnimationsEnabled()) {
        require(hoverCard->favoriteButton.Content().as<FrameworkElement>().Resources()
            .HasKey(winrt::box_value(vpaste::winui::FavoriteBounceResource)));
    }
    // 复原以便截图中保留收藏+未收藏混合展示。
    hoverCard->favorite = false;
    StyleFavoriteGlyph(*hoverCard, contrast);

    // 额外校验卡片置顶图钉悬停显隐、真实 XAML 命中测试、点击置顶切换、取消置顶及多主题回退。
    require(hoverCard->pinButton && hoverCard->pinButton.Visibility() == Visibility::Visible);
    ApplyRowTheme(contrast);
    co_await NextNativeFrame();
    require(hoverCard->pinButton.Background() != nullptr &&
        CheckCardActionInnerHits(hoverCard->pinButton, g_panel.root));

    const auto beforePin = requests.size();
    TriggerPinChange(CardTarget{L"b1-hover", hoverCard->recordId}, true);
    require(requests.size() > beforePin && hoverCard->pinned &&
        hoverCard->pinButton.Content().as<FontIcon>().Glyph() == L"\uE842");
    if (vpaste::winui::NativeAnimationsEnabled()) {
        require(hoverCard->pinButton.Content().as<FrameworkElement>().Resources()
            .HasKey(winrt::box_value(vpaste::winui::PinBounceResource)));
    }
    co_await NextNativeFrame();
    require(CheckCardActionInnerHits(hoverCard->pinButton, g_panel.root));

    // 取消置顶回到未置顶态后，仍须保留非空透明背景与中心命中区域，不得退化为命中黑洞。
    hoverCard->pinned = false;
    if (const auto pinIndex = static_cast<std::size_t>(hoverCard - g_panel.rows.data()); pinIndex < g_pinned.size()) {
        g_pinned[pinIndex] = false;
    }
    StylePinGlyph(*hoverCard, contrast);
    UpdatePinButtonVisibility(*hoverCard);
    co_await NextNativeFrame();
    require(hoverCard->pinButton.Background() != nullptr &&
        CheckCardActionInnerHits(hoverCard->pinButton, g_panel.root));

    // 切换 Light / Dark / HighContrast 主题后复测未置顶态 pinButton 命中区域，再恢复原主题。
    const auto originalThemeForPin = g_themeMode;
    WindowProc(g_panel.window, kSetTheme, 1, 0);
    ApplyRowTheme(false);
    co_await NextNativeFrame();
    require(CheckCardActionInnerHits(hoverCard->pinButton, g_panel.root));
    WindowProc(g_panel.window, kSetTheme, 2, 0);
    ApplyRowTheme(false);
    co_await NextNativeFrame();
    require(CheckCardActionInnerHits(hoverCard->pinButton, g_panel.root));
    ApplyRowTheme(true);
    co_await NextNativeFrame();
    require(CheckCardActionInnerHits(hoverCard->pinButton, g_panel.root));
    WindowProc(g_panel.window, kSetTheme, originalThemeForPin, 0);
    ApplyRowTheme(contrast);
    co_await NextNativeFrame();
    require(CheckCardActionInnerHits(hoverCard->pinButton, g_panel.root));

    g_pendingPinSelection.reset();
    g_pendingPinBounce.reset();

    // 3805: 校验 selectionBar 与 InfoBar 反馈条上浮渐入（保留 ThemeShadow Z 抬升且不损命中测试）。
    stage = 3805;
    ToggleQueueSelectionMode();
    co_await NextNativeFrame();
    require(g_panel.selectionBar.Visibility() == Visibility::Visible &&
        OwnsNativePointer(g_panel.cancelSelection, false, g_panel.root));
    if (!contrast) {
        require(g_panel.selectionBar.Translation().z == vpaste::winui::HoveredCardElevation);
    }
    ShowFeedback(L"已加入粘贴队列");
    co_await NextNativeFrame();
    require(g_panel.feedback.IsOpen());
    DismissFeedback();
    ToggleQueueSelectionMode();
    co_await NextNativeFrame();

    // 3806: 校验搜索栏横向展开/收起过渡与焦点稳定。
    stage = 3806;
    ShowSearch();
    co_await NextNativeFrame();
    require(g_panel.searchField.Visibility() == Visibility::Visible &&
        g_panel.search.FocusState() != FocusState::Unfocused);
    g_panel.search.Visibility(Visibility::Collapsed);
    co_await NextNativeFrame();
    require(g_panel.searchField.Visibility() == Visibility::Collapsed &&
        g_panel.searchButton.Visibility() == Visibility::Visible);

    // 3807: 校验场景化空状态（搜索无匹配 / 收藏为空 / 标签为空）。
    stage = 3807;
    SetSearchText(L"不存在关键词");
    if (g_searchTimer) g_searchTimer.Stop();
    ApplyResponse(R"({"id":9801,"op":"query","data":{"items":[],"hasMore":false}})");
    co_await NextNativeFrame();
    require(g_panel.emptyState.Visibility() == Visibility::Visible &&
        g_panel.emptyIcon && g_panel.emptyIcon.Glyph() == L"\uE721" &&
        g_panel.emptyState.Children().GetAt(1).as<TextBlock>().Text() == L"没有找到匹配的内容" &&
        winrt::unbox_value<winrt::hstring>(g_panel.resetFilters.Content()) == L"清空搜索");
    SetSearchText(L"");
    if (g_searchTimer) g_searchTimer.Stop();
    SelectBuiltinCategory(1, false);
    ApplyResponse(R"({"id":9802,"op":"query","data":{"items":[],"hasMore":false}})");
    co_await NextNativeFrame();
    require(g_panel.emptyIcon.Glyph() == L"\uE734" &&
        g_panel.emptyState.Children().GetAt(1).as<TextBlock>().Text() == L"还没有收藏的剪贴项" &&
        winrt::unbox_value<winrt::hstring>(g_panel.resetFilters.Content()) == L"查看全部");
    SelectBuiltinCategory(0, false);

    // 3808: 若指定截图目录，则输出 Light + Dark 双主题全套实机 WinUI 渲染截图。
    stage = 3808;
    if (artifacts) {
        const auto originalTheme = g_themeMode;
        const bool hadAcrylic = static_cast<bool>(g_panel.acrylicBackdrop);
        ConfigureAcrylicBackdrop(false);
        for (const int mode : {1, 2}) {
            const winrt::hstring suffix = mode == 1 ? L"light" : L"dark";
            WindowProc(g_panel.window, kSetTheme, mode, 0);
            // 恢复 4 张卡片 + 悬停态 + 顶栏更新 InfoBadge + 边缘渐隐
            RequestHistory();
            reply.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(g_latestHistoryRequestId)));
            ApplyResponse(winrt::to_string(reply.Stringify()));
            g_panel.root.Width(820);
            g_panel.root.UpdateLayout();
            co_await NextNativeFrame();
            if (g_panel.filterScroll.ScrollableWidth() > 20.0) {
                g_panel.filterScroll.ChangeView(winrt::box_value(28.0).as<winrt::Windows::Foundation::IReference<double>>(),
                    nullptr, nullptr, true);
                co_await NextNativeFrame();
            }
            UpdateFilterEdgeFades();
            if (auto *card = FindCard(L"b1-hover")) {
                card->pointerOver = true;
                UpdateCardHoverVisual(*card, contrast, false);
                UpdateFavoriteButtonVisibility(*card);
                vpaste::winui::ApplyElevation(card->surface, vpaste::winui::HoveredCardElevation, contrast, g_panel.shadowReceiver);
            }
            co_await CaptureNativeView(g_panel.root, artifacts, L"panel-main-cards-" + suffix + L".png");

            // 搜索框展开态 + 多选底栏 + InfoBar
            ShowSearch();
            SetSearchText(L"WinUI");
            if (g_searchTimer) g_searchTimer.Stop();
            ToggleQueueSelectionMode();
            ShowFeedback(L"已将 2 项加入粘贴队列");
            co_await NextNativeFrame();
            co_await CaptureNativeView(g_panel.root, artifacts, L"panel-search-selection-" + suffix + L".png");
            DismissFeedback();
            ToggleQueueSelectionMode();
            SetSearchText(L"");
            if (g_searchTimer) g_searchTimer.Stop();
            g_panel.search.Visibility(Visibility::Collapsed);
            co_await NextNativeFrame();

            // 搜索无匹配空状态
            SetSearchText(L"vPaste-no-match");
            if (g_searchTimer) g_searchTimer.Stop();
            ApplyResponse(R"({"id":9810,"op":"query","data":{"items":[],"hasMore":false}})");
            co_await NextNativeFrame();
            co_await CaptureNativeView(g_panel.root, artifacts, L"panel-empty-search-" + suffix + L".png");
            SetSearchText(L"");
            if (g_searchTimer) g_searchTimer.Stop();

            // 收藏为空状态
            SelectBuiltinCategory(1, false);
            ApplyResponse(R"({"id":9811,"op":"query","data":{"items":[],"hasMore":false}})");
            co_await NextNativeFrame();
            co_await CaptureNativeView(g_panel.root, artifacts, L"panel-empty-favorite-" + suffix + L".png");
            SelectBuiltinCategory(0, false);

            // 标签右键菜单（直接捕获已打开的 MenuFlyoutPresenter 弹出面，合到主题底色确保深/浅色清晰可读）
            const auto popupBackdrop = mode == 1 ? Rgb(246, 247, 249) : Rgb(44, 46, 52);
            if (const auto tTab = DynamicTab(L"b1-f1")) {
                if (const auto tMenu = DynamicTabMenu(tTab)) {
                    tMenu.ShowAt(tTab);
                    co_await NextNativeFrame();
                    const auto popups = Media::VisualTreeHelper::GetOpenPopupsForXamlRoot(g_panel.root.XamlRoot());
                    for (const auto &popup : popups) {
                        if (const auto presenter = popup.Child().try_as<MenuFlyoutPresenter>()) {
                            co_await CaptureNativeViewWithBackdrop(presenter, artifacts, L"tab-context-menu-" + suffix + L".png", popupBackdrop);
                            break;
                        }
                    }
                    co_await CloseNativeFlyout(tMenu);
                }
            }

            // + 添加标签下拉菜单
            addMenu.ShowAt(g_panel.addTag);
            co_await NextNativeFrame();
            for (const auto &popup : Media::VisualTreeHelper::GetOpenPopupsForXamlRoot(g_panel.root.XamlRoot())) {
                if (const auto presenter = popup.Child().try_as<MenuFlyoutPresenter>()) {
                    co_await CaptureNativeViewWithBackdrop(presenter, artifacts, L"add-tag-menu-" + suffix + L".png", popupBackdrop);
                    break;
                }
            }
            co_await CloseNativeFlyout(addMenu);

            // 系统托盘右键菜单（方案 A：固定名词 + Win11 滑块开关、4 项 Fluent 图标、Alt+V 快捷键、分隔线下方“更新并重启”与“退出”），
            // 分别导出 Light/Dark × 记录中(ON)/已暂停(OFF) 共 4 态实机截图。
            const auto trayBackdrop = mode == 1 ? Rgb(246, 247, 249) : Rgb(32, 36, 42);
            const std::string themeName = mode == 1 ? "light" : "dark";
            for (const bool trayPaused : {false, true}) {
                const std::string trayShow = std::string(R"({"op":"nativeTrayShow","data":{"anchor":[378,360,402,384],"workArea":[0,0,640,420],"monitorArea":[0,0,640,480],"dpiScale":1,"paused":)") +
                    (trayPaused ? "true" : "false") + R"(,"theme":")" + themeName + R"(","textScale":1,"updateReady":true,"mainShortcut":"Alt+V"}})";
                ApplyResponse(trayShow);
                co_await NextNativeFrame();
                co_await NextNativeFrame();
                if (g_panel.trayWindow) {
                    const auto trayRoot = g_panel.trayWindow->TestRoot().as<Grid>();
                    const winrt::hstring stateSuffix = trayPaused ? L"-off" : L"-on";
                    co_await CaptureNativeViewWithBackdrop(trayRoot, artifacts,
                        L"tray-menu-" + suffix + stateSuffix + L".png", trayBackdrop);
                    g_panel.trayWindow.reset();
                }
            }
        }
        g_panel.root.Width(originalRootWidth);
        g_panel.root.UpdateLayout();
        ConfigureAcrylicBackdrop(hadAcrylic);
        WindowProc(g_panel.window, kSetTheme, originalTheme, 0);
    }
    stage = 3809;
    std::fprintf(stderr, "WinUI Batch 1 polish probe passed (stage=%u)\n", stage);
}

// 记录 RunNativeShellRegression 拦截到的每条请求的真实单调发出时刻，用于精确校验 140ms 防抖实发耗时。
std::vector<std::chrono::steady_clock::time_point> g_testRequestTimes;

winrt::Windows::Foundation::IAsyncAction TestGifCardPreviewPr1Regressions(
    std::vector<std::string> &requests, std::uint32_t &stage);

winrt::fire_and_forget RunNativeShellRegression(
    std::shared_ptr<std::promise<std::pair<HRESULT, std::uint32_t>>> completion) {
    std::uint32_t stage = 1;
    std::fprintf(stderr, "WinUI shell: starting control scenarios\n");
    try {
        using namespace winrt::Microsoft::UI::Xaml;
        using namespace winrt::Microsoft::UI::Xaml::Controls;
        using namespace winrt::Windows::Data::Json;
        co_await AwaitDockRevealForTest();
        struct RestoreRequest {
            PanelRequest previous = g_request;
            ~RestoreRequest() { g_request = previous; }
        } restoreRequest;
        static std::vector<std::string> requests;
        requests.clear();
        g_testRequestTimes.clear();
        g_request = +[](const std::uint8_t *data, std::size_t length) {
            g_testRequestTimes.push_back(std::chrono::steady_clock::now());
            requests.emplace_back(reinterpret_cast<const char *>(data), length);
        };
    if (GetEnvironmentVariableW(L"VPASTE_WINUI_BATCH1_POLISH_CHECK", nullptr, 0)) {
        co_await CheckBatch1Polish(requests, stage);
        completion->set_value({S_OK, stage});
        co_return;
    }
    if (GetEnvironmentVariableW(L"VPASTE_WINUI_GALLERY_MOTION_CHECK", nullptr, 0)) {
            co_await TestGalleryTabIndicator(stage);
            co_await TestGalleryIcons(stage, requests);
            completion->set_value({S_OK, stage});
            co_return;
        }
        if (GetEnvironmentVariableW(L"VPASTE_WINUI_OMNIBAR_CHECK", nullptr, 0)) {
            co_await TestSearchOmnibar(stage);
            completion->set_value({S_OK, stage});
            co_return;
        }
        if (GetEnvironmentVariableW(L"VPASTE_WINUI_HEADER_CHECK", nullptr, 0)) {
            co_await TestHeaderToolbar(stage);
            co_await vpaste::winui::TestAppActionsControls(g_panel.root, stage);
            stage = 3506;
            completion->set_value({S_OK, stage});
            co_return;
        }
        if (GetEnvironmentVariableW(L"VPASTE_WINUI_BACKDROP_CHECK", nullptr, 0)) {
            stage = 3400;
            co_await NextNativeFrame();
            const auto originalThemeMode = g_themeMode;
            const bool contrastNow = vpaste::winui::HighContrastEnabled();
            // 浅色默认：定制 0.58/0.14/#F4F6F4 亚克力 + 70%->20% 玻璃渐变顶栏 + 1 DIP 底线/顶高光。
            WindowProc(g_panel.window, kSetTheme, 1, 0);
            co_await NextNativeFrame();
            if (!contrastNow) {
                const auto headerGrad = g_panel.header.Background().try_as<Media::LinearGradientBrush>();
                winrt::check_hresult(headerGrad && headerGrad.GradientStops().Size() == 2 &&
                    headerGrad.GradientStops().GetAt(0).Color().A == 179 &&
                    headerGrad.GradientStops().GetAt(1).Color().A == 51 &&
                    g_panel.headerDivider && g_panel.headerDivider.Visibility() == Visibility::Visible &&
                    g_panel.headerHighlight && g_panel.headerHighlight.Visibility() == Visibility::Visible &&
                    g_panel.header.BorderThickness() == vpaste::winui::UniformThickness(0) ? S_OK : E_FAIL);
                if (g_panel.acrylicBackdrop) {
                    const auto applied = g_panel.acrylicBackdrop->TestAppliedRecipe();
                    winrt::check_hresult(applied && applied->mode == vpaste::winui::AcrylicMaterialMode::Custom &&
                        std::fabs(applied->luminosityOpacity - 0.58f) < 1e-4f &&
                        std::fabs(applied->tintOpacity - 0.14f) < 1e-4f &&
                        applied->tintColor.R == 0xF4 && applied->tintColor.G == 0xF6 && applied->tintColor.B == 0xF4
                        ? S_OK : E_FAIL);
                }
            }
            // 深色默认：ResetProperties 后纯原生 Default 亚克力 + 全透明顶栏 + 隐藏底线/顶高光。
            WindowProc(g_panel.window, kSetTheme, 2, 0);
            co_await NextNativeFrame();
            if (!contrastNow) {
                winrt::check_hresult(g_panel.header.Background().as<Media::SolidColorBrush>().Color().A == 0 &&
                    g_panel.headerDivider && g_panel.headerDivider.Visibility() == Visibility::Collapsed &&
                    g_panel.headerHighlight && g_panel.headerHighlight.Visibility() == Visibility::Collapsed &&
                    g_panel.header.BorderThickness() == vpaste::winui::UniformThickness(0) ? S_OK : E_FAIL);
                if (g_panel.acrylicBackdrop) {
                    const auto applied = g_panel.acrylicBackdrop->TestAppliedRecipe();
                    winrt::check_hresult(applied && applied->mode == vpaste::winui::AcrylicMaterialMode::Default
                        ? S_OK : E_FAIL);
                }
            }
            WindowProc(g_panel.window, kSetTheme, originalThemeMode, 0);
            co_await NextNativeFrame();
            stage = 3401;
            if (winrt::Microsoft::UI::Composition::SystemBackdrops::DesktopAcrylicController::IsSupported()) {
                winrt::check_hresult(g_panel.acrylicBackdrop ? S_OK : E_FAIL);
                WindowProc(g_panel.window, WM_ACTIVATE, WA_ACTIVE, 0);
                winrt::check_hresult(g_panel.acrylicBackdrop->TestInputActive() ? S_OK : E_FAIL);
                co_await NextNativeFrame();
                stage = 3411;
                winrt::check_hresult(g_panel.acrylicBackdrop->TestInputActive() ? S_OK : E_FAIL);
                WindowProc(g_panel.window, WM_ACTIVATE, WA_INACTIVE, 0);
                winrt::check_hresult(!g_panel.acrylicBackdrop->TestInputActive() ? S_OK : E_FAIL);
                WindowProc(g_panel.window, WM_ACTIVATE, WA_CLICKACTIVE, 0);
                winrt::check_hresult(g_panel.acrylicBackdrop->TestInputActive() ? S_OK : E_FAIL);
            }
            stage = 3402;
            SetVisible(false, false, false);
            g_panel.dockFramePresented = false;
            SetVisible(true, false, false);
            winrt::check_hresult(g_panel.dockRevealTimer && !IsWindowVisible(g_panel.window) ? S_OK : E_FAIL);
            WindowProc(g_panel.window, kRefreshHistory, 0, 0);
            WindowProc(g_panel.window, kRefreshTags, 0, 0);
            winrt::check_hresult(g_panel.refreshHistoryOnReveal && g_panel.refreshTagsOnReveal ? S_OK : E_FAIL);
            const auto canceled = g_panel.dockRevealGeneration;
            WindowProc(g_panel.window, kToggleWindow, 0, 0);
            winrt::check_hresult(!g_panel.dockRevealTimer && !IsWindowVisible(g_panel.window) &&
                !g_panel.refreshHistoryOnReveal && !g_panel.refreshTagsOnReveal ? S_OK : E_FAIL);
            SetVisible(true, false, false);
            WindowProc(g_panel.window, kDockRevealReady, canceled, 0);
            winrt::check_hresult(g_panel.dockRevealTimer && !IsWindowVisible(g_panel.window) ? S_OK : E_FAIL);

            stage = 3412;
            // Deliver the compositor completion message for the current show.
            WindowProc(g_panel.window, kDockRevealReady, g_panel.dockRevealGeneration, 0);
            winrt::check_hresult(PanelVisible() && g_panel.dockFramePresented && !g_panel.dockRevealTimer ? S_OK : E_FAIL);
            SetVisible(false, false, false);
            g_panel.dockFramePresented = false;
            SetVisible(true, false, false);
            winrt::check_hresult(g_panel.dockRevealTimer && !IsWindowVisible(g_panel.window) ? S_OK : E_FAIL);

            stage = 3403;
            // Simulate an island whose compositor does not report a hidden frame.
            g_panel.dockRendered.revoke();
            const winrt::apartment_context ui;
            co_await winrt::resume_after(std::chrono::milliseconds(160));
            co_await ui;
            winrt::check_hresult(IsWindowVisible(g_panel.window) && !g_panel.dockRevealTimer ? S_OK : E_FAIL);
            SetVisible(false, false, false);
            SetVisible(true, false, false);
            winrt::check_hresult(IsWindowVisible(g_panel.window) && !g_panel.dockRevealTimer ? S_OK : E_FAIL);

            stage = 3404;
            co_await NextNativeFrame();
            const auto brushColor = [](const auto &brush) { return brush.template as<Media::SolidColorBrush>().Color(); };
            const auto selected = g_panel.filter.SelectedItem();
            const auto tabRoot = Media::VisualTreeHelper::GetChild(selected, 0).as<Grid>();
            const auto underline = g_panel.tabIndicator->TestGeometry();
            const auto selectedBounds = g_panel.tabIndicator->Target();
            const auto tabChildren = tabRoot.Children();
            winrt::check_hresult(selected.IsSelected() && brushColor(tabRoot.Background()).A == 0 &&
                std::none_of(tabChildren.begin(), tabChildren.end(), [](auto const &child) {
                    return child.template as<FrameworkElement>().Name() == L"VPasteFilterSelectionSurface";
                }) && tabRoot.FindName(L"PART_SelectionVisual").as<UIElement>().Visibility() == Visibility::Collapsed &&
                underline && underline.Size().y == 3 && std::abs(selectedBounds.Width - selected.ActualWidth()) < 0.5 &&
                g_panel.filterStrip.Spacing() == 8 ? S_OK : E_FAIL);

            stage = 3405;
            ApplyResponse(R"({"id":3404,"op":"query","data":{"items":[{"hash":"backdrop","previewText":"Surface fixture"}]}})");
            ShowSearch();
            co_await NextNativeFrame();
            const auto card = g_panel.rows.at(0).surface;
            const auto cardStyle = Application::Current().Resources().Lookup(winrt::box_value(L"VPaste.Surface")).as<Style>();
            const std::uint8_t expectedCardAlpha = (contrastNow || IsDarkTheme()) ? 255 : 230;
            winrt::check_hresult(Media::VisualTreeHelper::GetParent(g_panel.history) == g_panel.root &&
                g_panel.shadowReceiver.Children().Size() == 0 && !g_panel.history.Background() &&
                g_panel.history.Padding() == Thickness{16, 8, 16, 8} && card.Style() == cardStyle &&
                card.CornerRadius() == vpaste::winui::UniformRadius(14) && card.Margin() == Thickness{8, 4, 8, 4} &&
                card.BorderThickness() == vpaste::winui::UniformThickness(1) &&
                brushColor(card.Background()).A == expectedCardAlpha
                ? S_OK : E_FAIL);

            stage = 3406;
            WindowProc(g_panel.window, kSetTheme, 1, 0);
            co_await NextNativeFrame();
            const auto light = brushColor(card.Background());
            const auto lightSearch = brushColor(g_panel.searchField.Background());
            if (!contrastNow) {
                winrt::check_hresult(light.A == 230 &&
                    card.ReadLocalValue(Controls::Border::BorderBrushProperty()) == DependencyProperty::UnsetValue() &&
                    brushColor(card.BorderBrush()).A < 64 ? S_OK : E_FAIL);
            }
            WindowProc(g_panel.window, kSetTheme, 2, 0);
            co_await NextNativeFrame();
            const auto darkCard = brushColor(card.Background());
            winrt::check_hresult(g_panel.rows.at(0).surface == card &&
                (contrastNow || (darkCard.A == 255 && light != darkCard &&
                 lightSearch != brushColor(g_panel.searchField.Background()))) ? S_OK : E_FAIL);
            completion->set_value({S_OK, stage}); co_return;
        }
        if (GetEnvironmentVariableW(L"VPASTE_WINUI_SEARCH_CHECK", nullptr, 0)) {
            co_await CheckSearchSendFailure(requests, stage);
            completion->set_value({S_OK, stage}); co_return;
        }
        if (GetEnvironmentVariableW(L"VPASTE_WINUI_MENU_FOCUS_CHECK", nullptr, 0)) {
            co_await CheckMenuOpeningFocus(stage);
            completion->set_value({S_OK, stage}); co_return;
        }
        if (GetEnvironmentVariableW(L"VPASTE_WINUI_TRAY_CHECK", nullptr, 0)) {
            co_await CheckNativeTray(requests, stage);
            completion->set_value({S_OK, stage}); co_return;
        }
        if (GetEnvironmentVariableW(L"VPASTE_WINUI_CARD_EDITORS_CHECK", nullptr, 0)) {
            Border fixture;
            g_panel.xamlSource.Content(fixture); ResizeIsland();
            co_await vpaste::winui::TestRecordTagEditorControls(fixture, stage);
            co_await vpaste::winui::TestFilterEditorControls(fixture, stage);
            completion->set_value({S_OK, stage}); co_return;
        }
        if (GetEnvironmentVariableW(L"VPASTE_WINUI_NAME_EMOJI_CHECK", nullptr, 0)) {
            co_await CheckNameEmojiPalette(requests, stage);
            completion->set_value({S_OK, stage}); co_return;
        }
        if (GetEnvironmentVariableW(L"VPASTE_WINUI_CARD_MENU_CHECK", nullptr, 0)) {
            co_await CheckCardContextMenu(requests, stage);
            completion->set_value({S_OK, stage}); co_return;
        }
        if (GetEnvironmentVariableW(L"VPASTE_WINUI_HISTORY_REMOVAL_CHECK", nullptr, 0)) {
            co_await CheckHistoryRemoval(requests, stage);
            completion->set_value({S_OK, stage}); co_return;
        }
        if (GetEnvironmentVariableW(L"VPASTE_WINUI_EDGE_HOVER_CHECK", nullptr, 0)) {
            co_await CheckHistoryEdgeHover(stage);
            completion->set_value({S_OK, stage}); co_return;
        }
        if (GetEnvironmentVariableW(L"VPASTE_WINUI_DRAG_OUT_HIDE_CHECK", nullptr, 0)) {
            co_await CheckCardDragOutHide(requests, stage);
            completion->set_value({S_OK, stage}); co_return;
        }
        if (GetEnvironmentVariableW(L"VPASTE_WINUI_EDITOR_OPEN_CHECK", nullptr, 0)) {
            stage = 320;
            WindowProc(g_panel.window, kSetLanguage, true, 0);
            ApplyResponse(R"({"op":"nativeEditorOpen","data":{"generation":90,"kind":"editor","error":"editor.missing",
                "rect":{"x":80,"y":80,"width":420,"height":350},"durationMs":0,"easing":[0,0,1,1]}})");
            winrt::check_hresult(!g_panel.textEditor && g_panel.feedback.IsOpen() &&
                g_panel.feedback.Message() == L"The original clipboard record is no longer available." &&
                std::any_of(requests.begin(), requests.end(), [](auto const &bytes) {
                    const auto request = JsonObject::Parse(winrt::to_hstring(bytes));
                    return request.GetNamedString(L"op") == L"nativeEditorClose" && request.GetNamedString(L"argument") == L"90";
                }) ? S_OK : E_FAIL);
            // 3201: 非 editor.missing 的加载错误需透出精准文案，而非被吞成泛化重试提示。
            stage = 3201;
            ApplyResponse(R"({"op":"nativeEditorOpen","data":{"generation":901,"kind":"editor","error":"editor.tooLarge",
                "rect":{"x":80,"y":80,"width":420,"height":350},"durationMs":0,"easing":[0,0,1,1]}})");
            winrt::check_hresult(!g_panel.textEditor && g_panel.feedback.IsOpen() &&
                g_panel.feedback.Message() == L"The content exceeds the supported size." ? S_OK : E_FAIL);
            ApplyResponse(R"({"op":"nativeEditorOpen","data":{"generation":902,"kind":"editor","error":"editor.unsupported",
                "rect":{"x":80,"y":80,"width":420,"height":350},"durationMs":0,"easing":[0,0,1,1]}})");
            winrt::check_hresult(!g_panel.textEditor && g_panel.feedback.IsOpen() &&
                g_panel.feedback.Message() == L"This item does not support text editing." ? S_OK : E_FAIL);
            stage = 324;
            RequestHistory();
            auto rows = JsonObject::Parse(LR"({"op":"query","data":{"items":[
                {"id":40,"hash":"edited-a","itemType":"Text","previewText":"Original A"},
                {"id":41,"hash":"other-b","itemType":"Text","previewText":"Other B"}]}})");
            rows.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(g_latestHistoryRequestId)));
            ApplyResponse(winrt::to_string(rows.Stringify()));
            const auto open = SendRequest(L"edit", L"edited-a");
            winrt::check_hresult(open && !SendRequest(L"edit", L"other-b") ? S_OK : E_FAIL);
            ApplyResponse(R"({"op":"nativeEditorOpen","data":{"generation":91,"kind":"editor","text":"Original A",
                "rect":{"x":80,"y":80,"width":420,"height":350},"durationMs":0,"easing":[0,0,1,1]}})");
            auto ack = JsonObject::Parse(LR"({"op":"edit","data":{}})");
            ack.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(open)));
            ApplyResponse(winrt::to_string(ack.Stringify()));
            g_panel.history.SelectedIndex(1);
            ApplyResponse(R"({"op":"clipboardItemEdited","data":{"previousHash":"edited-a","hash":"saved-a"}})");
            ApplyResponse(R"({"op":"nativeEditorClosed","data":{"generation":90}})");
            winrt::check_hresult(g_panel.textEditor && g_selectedHash == L"other-b" ? S_OK : E_FAIL);
            ApplyResponse(R"({"op":"nativeEditorClosed","data":{"generation":91}})");
            winrt::check_hresult(!g_panel.textEditor && g_selectedHash == L"saved-a" &&
                g_panel.history.SelectedIndex() == 0 ? S_OK : E_FAIL);
            const auto refresh = [](JsonArray const &items) {
                JsonObject response, data;
                response.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(g_latestHistoryRequestId)));
                response.Insert(L"op", JsonValue::CreateStringValue(L"query"));
                data.Insert(L"items", items);
                response.Insert(L"data", data);
                ApplyResponse(winrt::to_string(response.Stringify()));
            };
            for (const int scenario : {0, 1, 2}) {
                const bool save = scenario == 1, moveSelection = scenario == 2;
                stage = moveSelection ? 329 : save ? 326 : 325;
                SetSearchText(L"editor start"); RequestHistory();
                const auto visible = JsonArray::Parse(LR"([
                    {"id":41,"hash":"other-b","itemType":"Text"},
                    {"id":40,"hash":"return-a","itemType":"Text"},
                    {"id":42,"hash":"other-c","itemType":"Text"}])");
                refresh(visible);
                const auto edit = SendRequest(L"edit", L"return-a");
                winrt::check_hresult(edit ? S_OK : E_FAIL);
                auto editor = JsonObject::Parse(LR"({"op":"nativeEditorOpen","data":{"kind":"editor","text":"Original A",
                    "rect":{"x":80,"y":80,"width":420,"height":350},"durationMs":0,"easing":[0,0,1,1]}})");
                const auto generation = JsonValue::CreateNumberValue(save ? 93 : 92);
                editor.GetNamedObject(L"data").Insert(L"generation", generation);
                ApplyResponse(winrt::to_string(editor.Stringify()));
                ack.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(edit)));
                ApplyResponse(winrt::to_string(ack.Stringify()));
                SetSearchText(L"only B"); RequestHistory();
                JsonArray filtered;
                filtered.Append(visible.GetAt(0));
                filtered.Append(visible.GetAt(2));
                refresh(filtered);
                SetSearchText(L"both records"); RequestHistory();
                if (save) {
                    ApplyResponse(R"({"op":"clipboardItemEdited","data":{"previousHash":"return-a","hash":"return-saved"}})");
                    visible.GetObjectAt(1).Insert(L"hash", JsonValue::CreateStringValue(L"return-saved"));
                }
                auto closed = JsonObject::Parse(LR"({"op":"nativeEditorClosed","data":{}})");
                closed.GetNamedObject(L"data").Insert(L"generation", generation);
                ApplyResponse(winrt::to_string(closed.Stringify()));
                if (moveSelection) g_panel.history.SelectedIndex(1);
                refresh(visible);
                const auto expected = moveSelection ? L"other-c" : save ? L"return-saved" : L"return-a";
                winrt::check_hresult(!g_panel.textEditor && g_selectedHash == expected &&
                    g_panel.history.SelectedIndex() == (moveSelection ? 2 : 1) ? S_OK : E_FAIL);
            }
            // 3291: 富文本 WebView 编辑器回退（无 nativeEditorOpen）保存与取消关闭后均应回焦到原记录或保存后的新 hash。
            stage = 3291;
            SetSearchText(L""); RequestHistory();
            refresh(JsonArray::Parse(LR"([
                {"id":50,"hash":"rich-a","itemType":"Text","isRichText":true},
                {"id":51,"hash":"rich-b","itemType":"Text","isRichText":true}])"));
            const auto richEdit = SendRequest(L"edit", L"rich-a");
            winrt::check_hresult(richEdit ? S_OK : E_FAIL);
            ack.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(richEdit)));
            ApplyResponse(winrt::to_string(ack.Stringify()));
            g_panel.history.SelectedIndex(1);
            ApplyResponse(R"({"op":"clipboardItemEdited","data":{"previousHash":"rich-a","hash":"rich-a-saved"}})");
            ApplyResponse(R"({"op":"editorClosed","data":{"hash":"rich-a-saved"}})");
            winrt::check_hresult(!g_panel.textEditor && g_selectedHash == L"rich-a-saved" &&
                g_panel.history.SelectedIndex() == 0 ? S_OK : E_FAIL);
            const auto richCancel = SendRequest(L"edit", L"rich-b");
            winrt::check_hresult(richCancel ? S_OK : E_FAIL);
            ack.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(richCancel)));
            ApplyResponse(winrt::to_string(ack.Stringify()));
            g_panel.history.SelectedIndex(0);
            ApplyResponse(R"({"op":"editorClosed","data":{"hash":"rich-b"}})");
            winrt::check_hresult(!g_panel.textEditor && g_selectedHash == L"rich-b" &&
                g_panel.history.SelectedIndex() == 1 ? S_OK : E_FAIL);
            // 3292: 粘贴队列窗口创建后，导出句柄 vpaste_winui_queue_handle() 应与队列 HWND 一致。
            stage = 3292;
            SetQueueViewActive(true);
            winrt::check_hresult(g_panel.queueWindow &&
                vpaste_winui_queue_handle() == reinterpret_cast<std::uintptr_t>(g_panel.queueWindow->Handle())
                ? S_OK : E_FAIL);
            SetQueueViewActive(false);
            completion->set_value({S_OK, stage}); co_return;
        }
        if (GetEnvironmentVariableW(L"VPASTE_WINUI_QUEUE_FEEDBACK_CHECK", nullptr, 0)) {
            stage = 327;
            ApplyResponse(R"({"op":"queueStateUpdate","data":{"revision":10,"active":true,"items":[{"hash":"queued-a"}]}})");
            const auto root = g_panel.queueView->Root().as<Grid>();
            const auto rows = root.Children().GetAt(1).as<ScrollViewer>().Content().as<StackPanel>();
            const auto feedback = root.Children().GetAt(3).as<InfoBar>();
            g_panel.queueView->SetError(L"Reverse failed after Add");
            ApplyResponse(R"({"id":80,"op":"queueAdd","data":{"revision":10,"active":true,"items":[{"hash":"queued-a"}]}})");
            winrt::check_hresult(rows.Children().Size() == 1 && feedback.IsOpen() &&
                feedback.Message() == L"Reverse failed after Add" ? S_OK : E_FAIL);
            stage = 328;
            ApplyResponse(R"({"id":80,"op":"queueAdd","data":{"revision":11,"active":true,
                "items":[{"hash":"queued-a"},{"hash":"queued-b"}]}})");
            winrt::check_hresult(rows.Children().Size() == 2 && feedback.IsOpen() &&
                feedback.Message() == L"Reverse failed after Add" ? S_OK : E_FAIL);
            completion->set_value({S_OK, stage}); co_return;
        }
        if (GetEnvironmentVariableW(L"VPASTE_WINUI_QUEUE_CHECK", nullptr, 0)) {
            stage = 321;
            WindowProc(g_panel.window, kSetLanguage, true, 0);
            RequestHistory();
            const auto result = [](const wchar_t *payload) {
                auto response = JsonObject::Parse(payload);
                response.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(g_latestHistoryRequestId)));
                ApplyResponse(winrt::to_string(response.Stringify()));
            };
            result(LR"({"op":"query","data":{"items":[{"hash":"batch-a"},{"hash":"batch-b"}]}})");
            ToggleQueueSelectionMode();
            g_panel.history.SelectedItems().Append(g_panel.history.Items().GetAt(0));
            SetSearchText(L"hide selected fixture"); RequestHistory();
            result(LR"({"op":"query","data":{"items":[{"hash":"batch-b"}],"hasMore":true,"nextId":11,"nextTime":1}})");
            winrt::check_hresult(g_queueSelectedHashes == std::vector<std::wstring>{L"batch-a"} && g_panel.queueAdd.IsEnabled() ? S_OK : E_FAIL);
            RequestMoreHistory();
            result(LR"({"op":"queryMore","data":{"items":[{"hash":"batch-c"}],"hasMore":false}})");
            winrt::check_hresult(g_queueSelectedHashes == std::vector<std::wstring>{L"batch-a"} && g_hashes.back() == L"batch-c" ? S_OK : E_FAIL);
            AddSelectedItemsToQueue();
            const auto first = g_queueSelectionAddRequest;
            winrt::check_hresult(first && g_queueSelectionAdding ? S_OK : E_FAIL);
            ToggleQueueSelectionMode(); ToggleQueueSelectionMode();
            g_panel.history.SelectedItems().Append(g_panel.history.Items().GetAt(0));
            const auto activeStatus = g_panel.status.Text();
            auto staleAdd = JsonObject::Parse(LR"({"op":"queueAdd","data":{"revision":2,"items":[]}})");
            staleAdd.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(first)));
            ApplyResponse(winrt::to_string(staleAdd.Stringify()));
            winrt::check_hresult(g_queueSelectedHashes == std::vector<std::wstring>{L"batch-b"} &&
                g_panel.queueAdd.IsEnabled() && g_panel.status.Text() == activeStatus ? S_OK : E_FAIL);
            stage = 322;
            const auto callback = std::exchange(g_request, nullptr);
            AddSelectedItemsToQueue();
            g_request = callback;
            winrt::check_hresult(g_queueSelectedHashes == std::vector<std::wstring>{L"batch-b"} && g_panel.queueAdd.IsEnabled() &&
                !g_queueSelectionAdding && g_panel.feedback.IsOpen() &&
                g_panel.feedback.Message() == L"Could not send the queue add request. Try again." ? S_OK : E_FAIL);
            stage = 323;
            AddSelectedItemsToQueue();
            const auto sendResult = [](JsonObject response) {
                response.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(g_queueSelectionAddRequest)));
                ApplyResponse(winrt::to_string(response.Stringify()));
            };
            sendResult(JsonObject::Parse(LR"({"op":"queueAdd","error":"Synthetic add failure"})"));
            winrt::check_hresult(g_queueSelectedHashes == std::vector<std::wstring>{L"batch-b"} && g_panel.queueAdd.IsEnabled() &&
                g_panel.feedback.Message() == L"Synthetic add failure" ? S_OK : E_FAIL);
            AddSelectedItemsToQueue();
            g_panel.history.SelectedItems().Append(g_panel.history.Items().GetAt(1));
            sendResult(JsonObject::Parse(LR"({"op":"queueAdd","data":{"revision":3,"items":[{"hash":"batch-b"}]}})"));
            winrt::check_hresult(g_queueSelectedHashes == std::vector<std::wstring>{L"batch-c"} && g_panel.queueAdd.IsEnabled() ? S_OK : E_FAIL);
            ToggleQueueSelectionMode();
            SetTagManagerActive(true);
            Border fixture;
            fixture.Padding(vpaste::winui::UniformThickness(12));
            g_panel.xamlSource.Content(fixture); ResizeIsland();
            co_await vpaste::winui::TestQueueConsolidationControls(fixture, stage);
            co_await vpaste::winui::TestQueueFailureRecoveryControls(fixture, stage);
            co_await vpaste::winui::TestQueueRowContinuityControls(fixture, stage);
            co_await vpaste::winui::TestQueuePointerReorderControls(fixture, stage);
            co_await vpaste::winui::TestQueueUndoExpiryControls(fixture, stage);
            co_await vpaste::winui::TestQueueFocusContinuityControls(fixture, stage);
            SetTagManagerActive(false);
            co_await CheckQueueDirectExit(requests, stage);
            completion->set_value({S_OK, stage}); co_return;
        }
        if (GetEnvironmentVariableW(L"VPASTE_WINUI_CARD_PREVIEW_CHECK", nullptr, 0)) {
            co_await vpaste::winui::TestCardPreviewControls(g_panel.root, stage);
            co_await CheckCardHoverScroll(stage);
            completion->set_value({S_OK, stage}); co_return;
        }
        if (GetEnvironmentVariableW(L"VPASTE_WINUI_READER_CHECK", nullptr, 0)) {
            co_await vpaste::winui::TestReaderControls(stage);
            completion->set_value({S_OK, stage}); co_return;
        }
        if (GetEnvironmentVariableW(L"VPASTE_WINUI_PREVIEW_TOOLBAR_CHECK", nullptr, 0)) {
            stage = 270;
            RequestHistory();
            auto rows = JsonObject::Parse(LR"({"op":"query","data":{"items":[{"id":10,"hash":"ocr-fixture","itemType":"Image"}]}})");
            rows.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(g_latestHistoryRequestId)));
            ApplyResponse(winrt::to_string(rows.Stringify()));
            MenuFlyout image;
            const auto recognize = [&] {
                const vpaste::winui::LanguageScope language;
                vpaste::winui::UseLanguage(true);
                return vpaste::winui::MakeImageTextAction(image, L"ocr-fixture", SendCardAction);
            }();
            image.Items().Append(recognize);
            const auto icon = CardCommandIconLayer(recognize, L"CardIconBase");
            winrt::check_hresult(icon && icon.Data() && recognize.Text() == L"Recognize text in image" ? S_OK : E_FAIL);
            image.ShowAt(g_panel.searchButton);
            co_await NextNativeFrame();
            Automation::Peers::FrameworkElementAutomationPeer::CreatePeerForElement(recognize)
                .GetPattern(Automation::Peers::PatternInterface::Invoke)
                .as<Automation::Provider::IInvokeProvider>().Invoke();
            co_await NextNativeFrame();
            winrt::check_hresult(!requests.empty() ? S_OK : E_FAIL);
            const auto request = JsonObject::Parse(winrt::to_hstring(requests.back()));
            winrt::check_hresult(request.GetNamedString(L"op") == L"imageText" &&
                request.GetNamedString(L"hash") == L"ocr-fixture" ? S_OK : E_FAIL);
            image.Hide();
            stage = 271;
            ApplyResponse(R"({"op":"nativeReader","data":{"generation":300,"kind":"ocr",
                "rect":{"x":80,"y":80,"width":680,"height":380},"durationMs":0,"easing":[0,0,1,1]}})");
            ApplyResponse(R"({"op":"nativeOcrState","data":{"generation":300,"record":{"status":"complete","text":"Original OCR"}}})");
            co_await NextNativeFrame();
            const auto findField = [](auto const &self, DependencyObject const &element) -> TextBox {
                if (const auto field = element.try_as<TextBox>()) return field;
                for (int i = 0; i < Media::VisualTreeHelper::GetChildrenCount(element); ++i)
                    if (const auto field = self(self, Media::VisualTreeHelper::GetChild(element, i))) return field;
                return nullptr;
            };
            const auto draft = findField(findField, g_panel.reader->TestRoot());
            winrt::check_hresult(draft ? S_OK : E_FAIL);
            draft.Text(L"Keep this OCR draft");
            const auto beforeDraft = requests.size();
            (void)SendRequest(L"panelBlur");
            (void)SendRequest(L"imageText", L"ocr-fixture");
            (void)SendRequest(L"dismiss");
            winrt::check_hresult(requests.size() == beforeDraft && g_panel.reader->HasOcrDraft() &&
                draft.Text() == L"Keep this OCR draft" && g_panel.feedback.IsOpen() ? S_OK : E_FAIL);
            ApplyResponse(R"({"op":"nativeReaderHide","data":{"generation":301}})");
            co_await NextNativeFrame();
            stage = 272;
            SetVisible(true, false, false);
            ApplyResponse(R"({"op":"nativeReader","data":{"generation":302,"kind":"ocr",
                "rect":{"x":80,"y":80,"width":680,"height":380},"durationMs":0,"easing":[0,0,1,1]}})");
            ApplyResponse(R"({"op":"nativeOcrState","data":{"generation":302,"record":{"status":"complete","text":"Original OCR"}}})");
            co_await NextNativeFrame();
            const auto hotkeyDraft = findField(findField, g_panel.reader->TestRoot());
            winrt::check_hresult(hotkeyDraft && PanelVisible() ? S_OK : E_FAIL);
            hotkeyDraft.Text(L"Keep the hotkey draft");
            WindowProc(g_panel.window, kToggleWindow, 0, 0);
            winrt::check_hresult(PanelVisible() && g_panel.reader->HasOcrDraft() &&
                hotkeyDraft.Text() == L"Keep the hotkey draft" ? S_OK : E_FAIL);
            stage = 273;
            const auto keep = g_panel.reader->TestDiscardDialog().as<ContentDialog>();
            winrt::check_hresult(keep && !keep.CloseButtonText().empty() ? S_OK : E_FAIL);
            keep.Hide();
            const auto promptDeadline = std::chrono::steady_clock::now() + std::chrono::seconds(2);
            while (g_panel.reader->TestDiscardDialog() && std::chrono::steady_clock::now() < promptDeadline)
                co_await NextNativeFrame();
            winrt::check_hresult(!g_panel.reader->TestDiscardDialog() && PanelVisible() &&
                g_panel.reader->HasOcrDraft() ? S_OK : E_FAIL);
            stage = 274;
            WindowProc(g_panel.window, kToggleWindow, 0, 0);
            const auto discard = g_panel.reader->TestDiscardDialog();
            winrt::check_hresult(discard ? S_OK : E_FAIL);
            const auto findButton = [](auto const &self, DependencyObject const &element, const wchar_t *name) -> Button {
                if (const auto button = element.try_as<Button>(); button && button.Name() == name) return button;
                for (int i = 0; i < Media::VisualTreeHelper::GetChildrenCount(element); ++i)
                    if (const auto button = self(self, Media::VisualTreeHelper::GetChild(element, i), name)) return button;
                return nullptr;
            };
            Button discardButton{nullptr};
            for (int frame = 0; frame < 60 && !discardButton; ++frame) {
                co_await NextNativeFrame();
                discardButton = findButton(findButton, discard, L"PrimaryButton");
            }
            winrt::check_hresult(discardButton && discardButton.IsLoaded() ? S_OK : E_FAIL);
            Automation::Peers::FrameworkElementAutomationPeer::CreatePeerForElement(discardButton)
                .GetPattern(Automation::Peers::PatternInterface::Invoke).as<Automation::Provider::IInvokeProvider>().Invoke();
            const auto hideDeadline = std::chrono::steady_clock::now() + std::chrono::seconds(2);
            while (PanelVisible() && std::chrono::steady_clock::now() < hideDeadline) co_await NextNativeFrame();
            winrt::check_hresult(!PanelVisible() ? S_OK : E_FAIL);
            ApplyResponse(R"({"op":"nativeReaderHide","data":{"generation":303}})");
            SetVisible(true, false, false);
            co_await NextNativeFrame();
            co_await vpaste::winui::TestReaderControls(stage);
            completion->set_value({S_OK, stage}); co_return;
        }
        if (GetEnvironmentVariableW(L"VPASTE_WINUI_CATEGORY_BENCHMARK", nullptr, 0)) {
            co_await BenchmarkCategorySwitches(); completion->set_value({S_OK, 259}); co_return;
        }
        if (GetEnvironmentVariableW(L"VPASTE_WINUI_DESKTOP_FOLLOWUP", nullptr, 0)) {
            co_await CheckDesktopFollowup(stage);
            CheckEmptySearchFocus(requests, stage);
            completion->set_value({S_OK, stage}); co_return;
        }
        const auto search = g_panel.search;
        winrt::check_hresult(search && g_panel.searchField.Children().Size() == 2 &&
            g_panel.searchField.Children().GetAt(1) == search ? S_OK : E_FAIL);
        ShowSearch();
        std::fprintf(stderr, "WinUI shell: search shown, awaiting frame\n");
        co_await NextNativeFrame();
        winrt::check_hresult(g_panel.searchButton.Visibility() == Visibility::Collapsed ? S_OK : E_FAIL);
        const auto editor = search;
        winrt::check_hresult(editor && MainInputArea(editor) == vpaste::winui::InputArea::Search &&
            !NativeControlOwnsKeys(editor) ? S_OK : E_FAIL);
        editor.Focus(FocusState::Programmatic);
        editor.Text(L"d"); RequestHistory();
        const auto olderQuery = g_latestQueryId;
        editor.Text(L"dd");
        editor.Text(L"ddd");
        auto stale = JsonObject::Parse(LR"({"op":"query","data":{"items":[]}})");
        stale.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(olderQuery)));
        ApplyResponse(winrt::to_string(stale.Stringify()));
        winrt::check_hresult(editor.Text() == L"ddd" && SearchText() == L"ddd" ? S_OK : E_FAIL);
        editor.Text(L"latest typed query");
        HandleMainKey({.key=VK_RETURN, .area=vpaste::winui::InputArea::Search});
        stage = 11;
        winrt::check_hresult(!requests.empty() &&
            JsonObject::Parse(winrt::to_hstring(requests.back())).GetNamedString(L"query") == L"latest typed query" &&
            g_searchSubmitRequestId == g_latestQueryId ? S_OK : E_FAIL);
        const auto submitted = g_searchSubmitRequestId;
        co_await NextNativeFrame();
        co_await NextNativeFrame();
        winrt::check_hresult(g_searchSubmitRequestId == submitted ? S_OK : E_FAIL);
        const auto beforeComposition = requests.size();
        HandleMainKey({.key=VK_RETURN, .composing=true, .area=vpaste::winui::InputArea::Search});
        winrt::check_hresult(requests.size() == beforeComposition ? S_OK : E_FAIL);
        stage = 111;
        const std::string ocrResponse = R"({"id":0,"op":"imageOcrUpdated","data":{}})";
        SearchCompositionChanged(true, editor.Text());
        editor.Text(L"输入法候选");
        const auto composingRequests = requests.size();
        SubmitSearch();
        ApplyResponse(ocrResponse);
        for (int frame = 0; frame < 12; ++frame) co_await NextNativeFrame();
        winrt::check_hresult(g_searchComposing && !g_searchTimer.IsRunning() && requests.size() == composingRequests &&
            SearchText() == L"输入法候选" && !g_searchSubmitRequestId ? S_OK : E_FAIL);
        SearchCompositionChanged(false, editor.Text());
        winrt::check_hresult(g_searchTimer.IsRunning() && g_searchTimer.Interval() == std::chrono::milliseconds(120) ? S_OK : E_FAIL);
        for (int frame = 0; frame < 90 && requests.size() == composingRequests; ++frame) co_await NextNativeFrame();
        winrt::check_hresult(requests.size() == composingRequests + 1 &&
            JsonObject::Parse(winrt::to_hstring(requests.back())).GetNamedString(L"query") == L"输入法候选" ? S_OK : E_FAIL);
        stage = 112;
        SetSearchText(L""); g_searchTimer.Stop();
        const auto noSearchRequests = requests.size();
        ApplyResponse(ocrResponse);
        winrt::check_hresult(requests.size() == noSearchRequests ? S_OK : E_FAIL);
        SetSearchText(L"ocr query"); g_searchTimer.Stop(); RequestHistory();
        const auto beforeOcrRefresh = g_latestQueryId;
        g_searchSubmitRequestId = beforeOcrRefresh;
        const auto pendingRequests = requests.size();
        ApplyResponse(ocrResponse);
        winrt::check_hresult(g_latestQueryId != beforeOcrRefresh &&
            g_searchSubmitRequestId == g_latestQueryId && requests.size() == pendingRequests + 1 &&
            JsonObject::Parse(winrt::to_hstring(requests.back())).GetNamedString(L"query") == L"ocr query" ? S_OK : E_FAIL);
        g_searchSubmitRequestId = 0;
        stage = 113;
        SetSearchText(L"category before debounce");
        winrt::check_hresult(g_searchTimer.IsRunning() ? S_OK : E_FAIL);
        const auto beforeCategory = requests.size();
        SelectBuiltinCategory(1);
        const auto categoryRequest = JsonObject::Parse(winrt::to_hstring(requests.back()));
        winrt::check_hresult(!g_searchTimer.IsRunning() && requests.size() == beforeCategory + 1 &&
            categoryRequest.GetNamedString(L"filter") == L"favorite" &&
            categoryRequest.GetNamedString(L"query") == L"category before debounce" ? S_OK : E_FAIL);
        SelectBuiltinCategory(0, false);
        stage = 12;
        // TextBox only exposes its clear button while it has a value.
        editor.Focus(FocusState::Programmatic);
        SetSearchText(L"Clear button fixture"); g_searchTimer.Stop();
        co_await NextNativeFrame();
        const auto clear = FindHistoryChild<Button>(editor);
        winrt::check_hresult(clear && NativeControlOwnsKeys(clear) ? S_OK : E_FAIL);
        const auto peer = Automation::Peers::FrameworkElementAutomationPeer::CreatePeerForElement(clear);
        const auto clearAction = peer ? peer.GetPattern(Automation::Peers::PatternInterface::Invoke)
            .try_as<Automation::Provider::IInvokeProvider>() : nullptr;
        winrt::check_hresult(clearAction ? S_OK : E_NOINTERFACE);
        clearAction.Invoke();
        co_await NextNativeFrame();
        winrt::check_hresult(SearchText().empty() && editor.Text().empty() &&
            g_searchSubmitRequestId == 0 && g_searchTimer.Interval() == std::chrono::milliseconds(40) ? S_OK : E_FAIL);
        search.Text(L"Escape test");
        stage = 13;
        HandleMainKey({.key=VK_ESCAPE, .area=vpaste::winui::InputArea::Search, .searchHasText=true});
        winrt::check_hresult(search.Text().empty() && search.Visibility() == Visibility::Visible ? S_OK : E_FAIL);
        HandleMainKey({.key=VK_ESCAPE, .area=vpaste::winui::InputArea::Search});
        winrt::check_hresult(search.Visibility() == Visibility::Collapsed ? S_OK : E_FAIL);
        // Escape posts history focus. Complete that interaction before opening
        // search again, rather than racing its queued focus handoff.
        co_await NextNativeFrame();
        winrt::check_hresult(search.Visibility() == Visibility::Collapsed ? S_OK : E_FAIL);
        stage = 131;
        const auto beforeSearchWidth = g_panel.root.ActualWidth();
        ShowSearch(); co_await NextNativeFrame();
        std::fprintf(stderr, "WinUI search feedback: widthBefore=%.2f widthAfter=%.2f visible=%d composing=%d editorLoaded=%d\n",
            beforeSearchWidth, g_panel.root.ActualWidth(), static_cast<int>(search.Visibility()), g_searchComposing, editor.IsLoaded());
        winrt::check_hresult(g_panel.root.ActualWidth() == beforeSearchWidth && search.Visibility() == Visibility::Visible &&
            !g_searchComposing ? S_OK : E_FAIL);
        stage = 1311;
        vpaste::winui::FadeFeedback(editor, false);
        winrt::check_hresult(editor.Opacity() == 1 && !editor.Resources().HasKey(winrt::box_value(vpaste::winui::FeedbackAnimationResource)) ? S_OK : E_FAIL);
        search.Visibility(Visibility::Collapsed);
        g_searchTimer.Stop();
        stage = 2;
        std::fprintf(stderr, "WinUI shell: history geometry\n");
        RequestHistory();
        std::fprintf(stderr, "WinUI shell: requested history\n");
        auto response = JsonObject::Parse(
            LR"({"op":"query","data":{"items":[{"hash":"shell-parity","itemType":"Text","previewText":"Clipboard card"}],"hasMore":false}})");
        response.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(g_latestHistoryRequestId)));
        ApplyResponse(winrt::to_string(response.Stringify()));
        std::fprintf(stderr, "WinUI shell: applied history\n");
        co_await NextNativeFrame();
        std::fprintf(stderr, "WinUI shell: history frame ready\n");
        const auto container = g_panel.history.ContainerFromIndex(0).as<ListViewItem>();
        ApplyRowTheme(false);
        winrt::check_hresult(!container.UseSystemFocusVisuals() &&
            g_panel.rows[0].surface.Shadow() && g_panel.rows[0].surface.Translation().z > 0 ? S_OK : E_FAIL);
        const auto bodyPosition = g_panel.rows[0].body.TransformToVisual(g_panel.root).TransformPoint({0, 0});
        g_selectedHash.clear(); ApplyRowTheme(false); g_panel.root.UpdateLayout();
        const auto unselectedPosition = g_panel.rows[0].body.TransformToVisual(g_panel.root).TransformPoint({0, 0});
        winrt::check_hresult(bodyPosition == unselectedPosition && g_panel.rows[0].surface.BorderThickness().Left == 1 ? S_OK : E_FAIL);
        g_selectedHash = g_hashes[0]; ApplyRowTheme(false);
        const auto outline = g_panel.rows[0].outline;
        winrt::check_hresult(outline.Visibility() == Visibility::Visible &&
            outline.CornerRadius().TopLeft == kCardRadius + 4 && outline.BorderThickness().Left == 2 &&
            !outline.IsHitTestVisible() ? S_OK : E_FAIL);
        ApplyRowTheme(true);
        winrt::check_hresult(container.UseSystemFocusVisuals() && !g_panel.rows[0].surface.Shadow() &&
            outline.Visibility() == Visibility::Collapsed ? S_OK : E_FAIL);
        ApplyRowTheme(false);
        stage = 3;
        WindowProc(g_panel.window, WM_ACTIVATE, WA_INACTIVE, 0);
        winrt::check_hresult(!requests.empty() &&
            JsonObject::Parse(winrt::to_hstring(requests.back())).GetNamedString(L"op") == L"panelBlur" ? S_OK : E_FAIL);
        stage = 4;
        const auto commands = g_panel.commands.Children();
        winrt::check_hresult(commands.Size() == 7 && commands.GetAt(0) == g_panel.appActions->DeveloperGroup() &&
            commands.GetAt(1) == g_panel.appActions->ToolsButton() &&
            commands.GetAt(2) == g_panel.undoDelete && g_panel.undoDelete.Visibility() == Visibility::Collapsed &&
            commands.GetAt(3) == g_panel.queueOpen && commands.GetAt(4) == g_panel.settings &&
            commands.GetAt(5) == g_panel.appActions->UpdateButton() &&
            g_panel.filterStrip.Children().GetAt(g_panel.filterStrip.Children().Size() - 1) == g_panel.addTag ? S_OK : E_FAIL);
        stage = 5;
        PanelLayout previewOriginalLayout{};
        winrt::check_hresult(vpaste_winui_get_layout(&previewOriginalLayout));
        auto previewLayout = previewOriginalLayout;
        ++previewLayout.x;
        winrt::check_hresult(vpaste_winui_set_preview_layout(&previewLayout));
        PanelLayout appliedPreviewLayout{};
        winrt::check_hresult(vpaste_winui_get_layout(&appliedPreviewLayout));
        winrt::check_hresult(appliedPreviewLayout.x == previewLayout.x ? S_OK : E_FAIL);
        winrt::check_hresult(vpaste_winui_set_preview_layout(&previewOriginalLayout));
        const bool wasVisible = IsWindowVisible(g_panel.window) != FALSE;
        const bool wasHitTestVisible = g_panel.root.IsHitTestVisible();
        const HWND foregroundBeforePreview = GetForegroundWindow();
        winrt::check_hresult(vpaste_winui_size_preview(true, false));
        winrt::check_hresult(IsWindowVisible(g_panel.window) && !g_panel.root.IsHitTestVisible() &&
            GetForegroundWindow() == foregroundBeforePreview &&
            WindowProc(g_panel.window, WM_NCHITTEST, 0, 0) == HTTRANSPARENT
            ? S_OK : E_FAIL);
        winrt::check_hresult(vpaste_winui_size_preview(false, wasVisible));
        winrt::check_hresult((IsWindowVisible(g_panel.window) != FALSE) == wasVisible &&
            g_panel.root.IsHitTestVisible() == wasHitTestVisible ? S_OK : E_FAIL);
        winrt::check_hresult(WindowProc(g_panel.window, WM_NCHITTEST, 0, 0) == HTCLIENT ? S_OK : E_FAIL);
        const winrt::apartment_context ui;
        for (int tick = 0; tick < 60 && g_panel.dockMotion->Running(); ++tick) {
            co_await winrt::resume_after(std::chrono::milliseconds(16)); co_await ui;
        }
        RECT outer{}, client{};
        winrt::check_bool(GetWindowRect(g_panel.window, &outer) && GetClientRect(g_panel.window, &client));
        winrt::check_hresult((GetWindowLongPtrW(g_panel.window, GWL_STYLE) & WS_THICKFRAME) &&
            outer.right - outer.left == client.right && outer.bottom - outer.top == client.bottom &&
            g_panel.header.Shadow() && !g_panel.searchButton.Shadow() && !g_panel.rows[0].tagChip.IsHitTestVisible() ? S_OK : E_FAIL);
        {
            // 校验停靠态去 DWM 四边灰线 + 未缩放顶边 1 DIP 主题分隔线，以及标签管理态与高对比度态恢复系统边框。
            const bool contrast = vpaste::winui::HighContrastEnabled();
            winrt::check_hresult(g_panel.xamlSource.Content() == g_panel.dockHost &&
                g_panel.dockHost.Children().Size() == 2 &&
                g_panel.dockHost.Children().GetAt(0) == g_panel.viewport &&
                g_panel.dockHost.Children().GetAt(1) == g_panel.topBorder &&
                g_panel.topBorder.Height() == 1 &&
                !g_panel.topBorder.IsHitTestVisible() &&
                g_panel.topBorder.Background() != nullptr &&
                g_panel.topBorder.Visibility() == (contrast ? Visibility::Collapsed : Visibility::Visible) &&
                g_panel.root.Children().GetAt(0) == g_panel.header &&
                g_panel.header.Height() == kHeaderHeight ? S_OK : E_FAIL);
            COLORREF borderColor = 0;
            if (SUCCEEDED(DwmGetWindowAttribute(g_panel.window, DWMWA_BORDER_COLOR, &borderColor, sizeof(borderColor)))) {
                const COLORREF expectedDockBorder = contrast ? DWMWA_COLOR_DEFAULT : DWMWA_COLOR_NONE;
                winrt::check_hresult(borderColor == expectedDockBorder ? S_OK : E_FAIL);
            }
            ApplyWindowBorderPolicy(true);
            winrt::check_hresult(g_panel.topBorder.Visibility() == Visibility::Collapsed ? S_OK : E_FAIL);
            if (SUCCEEDED(DwmGetWindowAttribute(g_panel.window, DWMWA_BORDER_COLOR, &borderColor, sizeof(borderColor)))) {
                winrt::check_hresult(borderColor == DWMWA_COLOR_DEFAULT ? S_OK : E_FAIL);
            }
            ApplyWindowBorderPolicy(contrast);
            winrt::check_hresult(g_panel.topBorder.Visibility() == (contrast ? Visibility::Collapsed : Visibility::Visible) ? S_OK : E_FAIL);

            SetTagManagerActive(true);
            co_await NextNativeFrame();
            winrt::check_hresult(g_panel.topBorder.Visibility() == Visibility::Collapsed ? S_OK : E_FAIL);
            if (SUCCEEDED(DwmGetWindowAttribute(g_panel.window, DWMWA_BORDER_COLOR, &borderColor, sizeof(borderColor)))) {
                winrt::check_hresult(borderColor == DWMWA_COLOR_DEFAULT ? S_OK : E_FAIL);
            }

            SetTagManagerActive(false);
            co_await NextNativeFrame();
            winrt::check_hresult(g_panel.xamlSource.Content() == g_panel.dockHost &&
                g_panel.topBorder.Visibility() == (contrast ? Visibility::Collapsed : Visibility::Visible) ? S_OK : E_FAIL);
            if (SUCCEEDED(DwmGetWindowAttribute(g_panel.window, DWMWA_BORDER_COLOR, &borderColor, sizeof(borderColor)))) {
                const COLORREF expectedRestoredBorder = contrast ? DWMWA_COLOR_DEFAULT : DWMWA_COLOR_NONE;
                winrt::check_hresult(borderColor == expectedRestoredBorder ? S_OK : E_FAIL);
            }
        }
        stage = 6;
        if (vpaste::winui::NativeAnimationsEnabled()) {
            SetVisible(false);
            // A normal dismiss must stay mapped until its slide finishes.
            winrt::check_hresult(IsWindowVisible(g_panel.window) ? S_OK : E_FAIL);
            for (int tick = 0; tick < 60 && IsWindowVisible(g_panel.window); ++tick) {
                co_await winrt::resume_after(std::chrono::milliseconds(16)); co_await ui;
            }
            winrt::check_bool(!IsWindowVisible(g_panel.window));
            RECT parked{}; winrt::check_bool(GetWindowRect(g_panel.window, &parked));
            winrt::check_hresult(EqualRect(&outer, &parked) ? S_OK : E_FAIL);
            SetVisible(true, false);
        }
        stage = 7;
        const auto searchIcon = g_panel.searchButton.Content().try_as<AnimatedIcon>();
        winrt::check_hresult(searchIcon && searchIcon.Width() == 16 && searchIcon.Height() == 16 ? S_OK : E_FAIL);
        for (const auto &command : {g_panel.queueOpen, g_panel.settings}) {
            const auto icon = command == g_panel.settings ? ReadAnimatedIcon(command).as<IconElement>() : command.Content().as<IconElement>();
            const auto bounds = icon.TransformToVisual(command).TransformBounds(
                {0, 0, static_cast<float>(icon.ActualWidth()), static_cast<float>(icon.ActualHeight())});
            std::fprintf(stderr, "WinUI toolbar icon center: x=%.1f y=%.1f command=%.1fx%.1f\n",
                bounds.X + bounds.Width / 2, bounds.Y + bounds.Height / 2, command.ActualWidth(), command.ActualHeight());
            winrt::check_hresult(std::abs(bounds.X + bounds.Width / 2 - command.ActualWidth() / 2) <= 1 &&
                std::abs(bounds.Y + bounds.Height / 2 - command.ActualHeight() / 2) <= 1 ? S_OK : E_FAIL);
        }
        stage = 8;
        SetQueueViewActive(true);
        const auto queueHandle = g_panel.queueWindow->Handle();
        const auto beforeFocus = GetForegroundWindow();
        winrt::check_bool(SetWindowPos(queueHandle, nullptr, -30000, -30000, 0, 0,
            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE));
        SendMessageW(queueHandle, WM_DISPLAYCHANGE, 0, 0);
        RECT queueBounds{}; winrt::check_bool(GetWindowRect(queueHandle, &queueBounds));
        const auto fitted = vpaste::winui::FitToMonitorWorkArea(queueBounds);
        winrt::check_hresult(EqualRect(&queueBounds, &fitted) && GetForegroundWindow() == beforeFocus ? S_OK : E_FAIL);
        SetQueueViewActive(false);
        stage = 9;
        // Keep valid user placement; a work-area notification must not center
        // the queue again or steal the paste target's foreground activation.
        const auto preserved = queueBounds;
        SendMessageW(queueHandle, WM_SETTINGCHANGE, SPI_SETWORKAREA, 0);
        winrt::check_bool(GetWindowRect(queueHandle, &queueBounds));
        winrt::check_hresult(EqualRect(&preserved, &queueBounds) && GetForegroundWindow() == beforeFocus ? S_OK : E_FAIL);
        stage = 10;
        if (vpaste::winui::NativeAnimationsEnabled()) {
            SetVisible(true, false, false);
            SetVisible(false);
            co_await winrt::resume_after(std::chrono::milliseconds(32)); co_await ui;
            PanelLayout snapshot{};
            winrt::check_hresult(vpaste_winui_get_layout(&snapshot));
            RECT moving{}; winrt::check_bool(GetWindowRect(g_panel.window, &moving));
            winrt::check_hresult(snapshot.y == g_dockedLayout.y && moving.top > snapshot.y &&
                snapshot.screenScale == g_dockedLayout.screenScale ? S_OK : E_FAIL);
            SetVisible(true, false);
            for (int tick = 0; tick < 60 && g_panel.dockMotion->Running(); ++tick) {
                co_await winrt::resume_after(std::chrono::milliseconds(16)); co_await ui;
            }
            winrt::check_bool(GetWindowRect(g_panel.window, &moving));
            winrt::check_hresult(PanelVisible() && moving.top == g_dockedLayout.y ? S_OK : E_FAIL);
        }
        stage = 11;
        SetVisible(false, true, false);
        winrt::check_hresult(!IsWindowVisible(g_panel.window) && !g_panel.dockMotion->Running() ? S_OK : E_FAIL);
        g_panel.dockMotion->SetVisible(true, true, false);
        winrt::check_hresult(IsWindowVisible(g_panel.window) && !g_panel.dockMotion->Running() ? S_OK : E_FAIL);
        g_panel.dockMotion->SetVisible(false, true, false);
        winrt::check_hresult(!IsWindowVisible(g_panel.window) && !g_panel.dockMotion->Running() ? S_OK : E_FAIL);
        SetVisible(true, false, false);
        stage = 12;
        const auto originalLayout = g_dockedLayout;
        SetVisible(false);
        auto replacementLayout = originalLayout; replacementLayout.x += 24;
        winrt::check_hresult(vpaste_winui_set_layout(&replacementLayout));
        winrt::check_hresult(!IsWindowVisible(g_panel.window) && !g_panel.dockMotion->Running() ? S_OK : E_FAIL);
        winrt::check_hresult(vpaste_winui_set_layout(&originalLayout));
        SetVisible(true, false, false);
        stage = 13;
        for (const auto scale : {1.0, 1.5, 2.0}) {
            const RECT work{static_cast<LONG>(-1920 * scale), static_cast<LONG>(-200 * scale), 0, static_cast<LONG>(840 * scale)};
            const RECT outside{work.right - 100, work.bottom - 50, work.right + 260, work.bottom + 398};
            const auto inside = vpaste::winui::ClampToWorkArea(outside, work);
            const auto again = vpaste::winui::ClampToWorkArea(inside, work);
            winrt::check_hresult(inside.left >= work.left && inside.top >= work.top && inside.right <= work.right &&
                inside.bottom <= work.bottom && inside.right - inside.left == 360 && inside.bottom - inside.top == 448 &&
                EqualRect(&inside, &again) ? S_OK : E_FAIL);
        }
        stage = 14;
        g_panel.filter.SelectedItem(g_panel.filter.Items().GetAt(1));
        co_await NextNativeFrame(); co_await NextNativeFrame();
        const auto selectedTab = g_panel.filter.SelectedItem();
        const auto selectedBounds = selectedTab.TransformToVisual(g_panel.tabIndicatorHost).TransformBounds(
            {0, 0, static_cast<float>(selectedTab.ActualWidth()), static_cast<float>(selectedTab.ActualHeight())});
        const auto indicatorBounds = g_panel.tabIndicator->Target();
        winrt::check_hresult(std::abs(indicatorBounds.X - selectedBounds.X) < 0.5 &&
            std::abs(indicatorBounds.Width - selectedBounds.Width) < 0.5 &&
            selectedTab.FontSize() == vpaste::winui::TabFontSize &&
            selectedTab.Icon().as<FontIcon>().FontSize() == 16 ? S_OK : E_FAIL);
        const auto indicatorColor = g_panel.tabIndicatorHost.BorderBrush().as<Media::SolidColorBrush>().Color();
        g_panel.tabIndicator->Move(selectedBounds, indicatorColor, true, false,
            static_cast<float>(g_panel.filterScroll.HorizontalOffset()));
        const auto line = g_panel.tabIndicator->TestGeometry();
        winrt::check_hresult(std::abs(line.Offset().x - (selectedBounds.X + 10)) < 0.5 &&
            std::abs(line.Size().x - (selectedBounds.Width - 20)) < 0.5 ? S_OK : E_FAIL);
        stage = 15;
        RECT changedDpi{originalLayout.x + 24, originalLayout.y, originalLayout.x + 24 + originalLayout.width,
            originalLayout.y + originalLayout.height};
        WindowProc(g_panel.window, WM_DPICHANGED, MAKEWPARAM(144, 144), reinterpret_cast<LPARAM>(&changedDpi));
        PanelLayout pending{}; winrt::check_hresult(vpaste_winui_get_layout(&pending));
        winrt::check_hresult(g_layoutPending && pending.x == changedDpi.left && pending.y == changedDpi.top ? S_OK : E_FAIL);
        winrt::check_hresult(vpaste_winui_set_layout(&originalLayout));
        winrt::check_hresult(!g_layoutPending && g_panel.root.Width() == originalLayout.width /
            (originalLayout.screenScale * originalLayout.panelScale) ? S_OK : E_FAIL);
        stage = 16;
        {
            const auto icon = g_panel.queueOpen.Content().as<FontIcon>();
            const auto settings = ReadAnimatedIcon(g_panel.settings);
            winrt::check_hresult(icon.Glyph() == L"\uF0E3" && icon.FontSize() == vpaste::winui::CompactIconSize &&
                icon.Width() == settings.Width() && icon.Height() == settings.Height() &&
                icon.Foreground().as<Media::SolidColorBrush>().Color() ==
                    settings.Foreground().as<Media::SolidColorBrush>().Color() ? S_OK : E_FAIL);
            Media::Imaging::RenderTargetBitmap bitmap;
            co_await bitmap.RenderAsync(icon);
            const auto buffer = co_await bitmap.GetPixelsAsync();
            std::vector<std::uint8_t> pixels(buffer.Length());
            winrt::Windows::Storage::Streams::DataReader::FromBuffer(buffer).ReadBytes(pixels);
            double weight = 0, centerX = 0, centerY = 0;
            for (int y = 0; y < bitmap.PixelHeight(); ++y) for (int x = 0; x < bitmap.PixelWidth(); ++x) {
                const auto alpha = pixels[(y * bitmap.PixelWidth() + x) * 4 + 3];
                weight += alpha; centerX += (x + 0.5) * alpha; centerY += (y + 0.5) * alpha;
            }
            winrt::check_hresult(weight > 0 ? S_OK : E_FAIL);
            std::fprintf(stderr, "WinUI queue artwork: size=%dx%d center=%.2f,%.2f\n",
                bitmap.PixelWidth(), bitmap.PixelHeight(), centerX / weight, centerY / weight);
            const auto iconSize = vpaste::winui::CompactIconSize;
            winrt::check_hresult(std::abs(centerX / weight / bitmap.PixelWidth() - 0.5) * iconSize < 1.25 &&
                std::abs(centerY / weight / bitmap.PixelHeight() - 0.5) * iconSize < 0.8 ? S_OK : E_FAIL);
        }
        g_tagIds = {10, 11, 12, 13};
        g_tagNames = {L"工作", L"A very long saved tag name", L"设计与资料", L"Project references"};
        RebuildTagFilter();
        winrt::Windows::Storage::StorageFolder artifactFolder{nullptr};
        wchar_t artifactDirectory[MAX_PATH]{};
        const auto artifactLength = GetEnvironmentVariableW(L"VPASTE_WINUI_ARTIFACT_DIR", artifactDirectory, MAX_PATH);
        if (artifactLength > 0) {
            winrt::check_hresult(artifactLength < MAX_PATH ? S_OK : E_INVALIDARG);
            artifactFolder = co_await winrt::Windows::Storage::StorageFolder::GetFolderFromPathAsync(artifactDirectory);
        }
        for (const bool english : {false, true}) for (const auto theme : {1, 2}) for (const float width : {640.0f, 960.0f}) {
            stage = 1601;
            WindowProc(g_panel.window, kSetLanguage, english, 0);
            WindowProc(g_panel.window, kSetTheme, theme, 0);
            g_panel.root.Width(width);
            UpdateSearchWidth();
            co_await NextNativeFrame(); co_await NextNativeFrame();
            g_panel.root.UpdateLayout();
            std::vector<SelectorBarItem> fixedTabs{g_panel.filter.Items().GetAt(0), g_panel.filter.Items().GetAt(1)};
            std::vector<SelectorBarItem> dynamicTabs;
            for (auto const &tab : g_panel.customTabs.Items()) dynamicTabs.push_back(tab);
            const auto checkTabVisual = [&](SelectorBarItem const &tab) {
                const auto tabRoot = Media::VisualTreeHelper::GetChild(tab, 0).as<Grid>();
                const auto label = tabRoot.FindName(L"PART_TextVisual").as<TextBlock>();
                winrt::check_hresult(label && label.ActualHeight() > 0 ? S_OK : E_FAIL);
                const auto labelBounds = label.TransformToVisual(tab).TransformBounds(
                    {0, 0, static_cast<float>(label.ActualWidth()), static_cast<float>(label.ActualHeight())});
                const auto error = std::abs(labelBounds.Y + labelBounds.Height / 2 - kHeaderHeight / 2);
                if (error > 1.5) std::fprintf(stderr, "WinUI tab centering: height=%.1f labelY=%.1f labelH=%.1f error=%.1f\n",
                    tab.ActualHeight(), labelBounds.Y, labelBounds.Height, error);
                winrt::check_hresult(std::abs(tab.ActualHeight() - kHeaderHeight) <= 0.5 && error <= 1.5 &&
                    label.TextWrapping() == TextWrapping::NoWrap &&
                    tab.ActualWidth() <= vpaste::winui::TabMaxWidth + 0.5 ? S_OK : E_FAIL);
            };
            float previousRight = 0;
            bool first = true;
            for (auto const &tab : fixedTabs) {
                checkTabVisual(tab);
                const auto bounds = tab.TransformToVisual(g_panel.filter).TransformBounds(
                    {0, 0, static_cast<float>(tab.ActualWidth()), static_cast<float>(tab.ActualHeight())});
                winrt::check_hresult((first || std::abs(bounds.X - previousRight - 8) <= 0.5) ? S_OK : E_FAIL);
                previousRight = bounds.X + bounds.Width; first = false;
            }
            winrt::check_hresult(g_panel.tabDivider.Visibility() == (dynamicTabs.empty() ? Visibility::Collapsed : Visibility::Visible) ? S_OK : E_FAIL);
            previousRight = 0;
            first = true;
            for (auto const &tab : dynamicTabs) {
                checkTabVisual(tab);
                const auto bounds = tab.TransformToVisual(g_panel.filterStrip).TransformBounds(
                    {0, 0, static_cast<float>(tab.ActualWidth()), static_cast<float>(tab.ActualHeight())});
                if (!first && std::abs(bounds.X - previousRight - 8) > 0.5)
                    std::fprintf(stderr, "WinUI tab gap: previousRight=%.1f nextX=%.1f\n", previousRight, bounds.X);
                winrt::check_hresult((first || std::abs(bounds.X - previousRight - 8) <= 0.5) ? S_OK : E_FAIL);
                previousRight = bounds.X + bounds.Width; first = false;
            }
            const auto addPosition = g_panel.addTag.TransformToVisual(g_panel.filterStrip).TransformPoint({0, 0});
            stage = 1602;
            winrt::check_hresult(std::abs(addPosition.X - previousRight - 8) <= 0.5 ? S_OK : E_FAIL);
            const auto &lastTab = dynamicTabs.back();
            g_panel.customTabs.SelectedItem(lastTab);
            BringSelectedTabIntoView(g_panel.customTabs);
            co_await NextNativeFrame(); co_await NextNativeFrame();
            const auto selectedBounds = lastTab.TransformToVisual(g_panel.filterScroll).TransformBounds(
                {0, 0, static_cast<float>(lastTab.ActualWidth()), static_cast<float>(kHeaderHeight)});
            stage = 1603;
            if (selectedBounds.X < -0.5 || selectedBounds.X + selectedBounds.Width > g_panel.filterScroll.ViewportWidth() + 0.5)
                std::fprintf(stderr, "WinUI selected tab viewport: english=%d theme=%d width=%.0f bounds=%.1f,%.1f viewport=%.1f offset=%.1f max=%.1f\n",
                    english, theme, width, selectedBounds.X, selectedBounds.Width,
                    g_panel.filterScroll.ViewportWidth(), g_panel.filterScroll.HorizontalOffset(), g_panel.filterScroll.ScrollableWidth());
            winrt::check_hresult(selectedBounds.X >= -0.5 &&
                selectedBounds.X + selectedBounds.Width <= g_panel.filterScroll.ViewportWidth() + 0.5 ? S_OK : E_FAIL);
            const auto root = Media::VisualTreeHelper::GetChild(lastTab, 0).as<Grid>();
            stage = 1604;
            winrt::check_hresult(root.FindName(L"PART_SelectionVisual").as<UIElement>().Visibility() == Visibility::Collapsed &&
                g_panel.tabIndicator->Target().Height == kHeaderHeight ? S_OK : E_FAIL);
            const auto selectedLabel = root.FindName(L"PART_TextVisual").as<TextBlock>();
            VisualStateManager::GoToState(lastTab, L"SelectedNormal", false);
            co_await NextNativeFrame();
            const auto selectedColor = selectedLabel.Foreground().as<Media::SolidColorBrush>().Color();
            const auto indicatorColor = g_panel.tabIndicatorHost.BorderBrush().as<Media::SolidColorBrush>().Color();
            stage = 1605;
            if (selectedColor != indicatorColor) std::fprintf(stderr,
                "WinUI selected tab: rgb=%u,%u,%u expected=%u,%u,%u\n",
                selectedColor.R, selectedColor.G, selectedColor.B,
                indicatorColor.R, indicatorColor.G, indicatorColor.B);
            winrt::check_hresult(selectedColor == indicatorColor ? S_OK : E_FAIL);
            if (artifactFolder) {
                const auto file = std::wstring{L"header-"} + (english ? L"en-" : L"zh-") +
                    (theme == 2 ? L"dark-" : L"light-") + std::to_wstring(static_cast<int>(width)) + L".png";
                co_await CaptureNativeView(g_panel.header, artifactFolder, winrt::hstring{file});
                ShowSearch(); co_await NextNativeFrame();
                co_await CaptureNativeView(g_panel.header, artifactFolder, winrt::hstring{L"search-" + file});
                g_panel.search.Visibility(Visibility::Collapsed);
            }
        }
        stage = 17;
        g_panel.root.UpdateLayout();
        const auto &card = g_panel.rows[0];
        const auto outlineBounds = card.outline.TransformToVisual(card.surface).TransformBounds(
            {0, 0, static_cast<float>(card.outline.ActualWidth()), static_cast<float>(card.outline.ActualHeight())});
        std::fprintf(stderr, "WinUI card outline: x=%.1f y=%.1f width=%.1f height=%.1f\n",
            outlineBounds.X, outlineBounds.Y, outlineBounds.Width, outlineBounds.Height);
        winrt::check_hresult(std::abs(outlineBounds.X + 4) <= 0.5 && std::abs(outlineBounds.Y + 4) <= 0.5 &&
            std::abs(outlineBounds.Width - kCardWidth - 8) <= 0.5 &&
            std::abs(outlineBounds.Height - kCardHeight - 8) <= 0.5 ? S_OK : E_FAIL);
        g_panel.history.SelectedIndex(0);
        ApplyRowTheme(false);
        co_await NextNativeFrame();
        Media::Imaging::RenderTargetBitmap selectedBitmap;
        co_await selectedBitmap.RenderAsync(g_panel.root);
        const auto selectedPixels = co_await selectedBitmap.GetPixelsAsync();
        std::vector<std::uint8_t> selectedBytes(selectedPixels.Length());
        winrt::Windows::Storage::Streams::DataReader::FromBuffer(selectedPixels).ReadBytes(selectedBytes);
        const auto edge = card.surface.TransformToVisual(g_panel.root).TransformPoint({kCardWidth / 2, -3});
        const auto pixelX = static_cast<std::size_t>(std::round(edge.X * selectedBitmap.PixelWidth() / g_panel.root.ActualWidth()));
        const auto pixelY = static_cast<std::size_t>(std::round(edge.Y * selectedBitmap.PixelHeight() / g_panel.root.ActualHeight()));
        const auto pixel = (pixelY * selectedBitmap.PixelWidth() + pixelX) * 4;
        const auto accent = card.outline.BorderBrush().as<Media::SolidColorBrush>().Color();
        winrt::check_hresult(pixel + 3 < selectedBytes.size() ? S_OK : E_FAIL);
        std::fprintf(stderr, "WinUI rendered outline: rgb=%u,%u,%u expected=%u,%u,%u\n",
            selectedBytes[pixel + 2], selectedBytes[pixel + 1], selectedBytes[pixel], accent.R, accent.G, accent.B);
        winrt::check_hresult(std::abs(selectedBytes[pixel + 2] - accent.R) <= 2 &&
            std::abs(selectedBytes[pixel + 1] - accent.G) <= 2 &&
            std::abs(selectedBytes[pixel] - accent.B) <= 2 ? S_OK : E_FAIL);
        if (artifactFolder) co_await CaptureNativeView(g_panel.root, artifactFolder, L"history-selection-outline.png");
        stage = 18;
        SetQueueViewActive(true);
        g_panel.history.SelectedItems().Append(g_panel.history.Items().GetAt(0));
        winrt::check_hresult(!g_queueSelectedHashes.empty() ? S_OK : E_FAIL);
        g_historyView.resetOnShow = false;
        const auto oldHistory = g_latestHistoryRequestId;
        const auto oldFilters = g_latestFiltersRequestId;
        AddSelectedItemsToQueue();
        winrt::check_hresult(g_queueSelectionAdding && g_queueSelectionAddRequest &&
            !g_queueSubmittedHashes.empty() ? S_OK : E_FAIL);
        stage = 181;
        ApplyResponse(R"({"op":"historyReset","data":{}})");
        winrt::check_hresult(g_queueSelectedHashes.empty() && !g_panel.queueAdd.IsEnabled() &&
            !g_queueSelectionAdding && !g_queueSelectionAddRequest && g_queueSubmittedHashes.empty() &&
            g_historyView.resetOnShow && g_latestHistoryRequestId > oldHistory &&
            g_latestFiltersRequestId > oldFilters ? S_OK : E_FAIL);
        auto emptyHistory = JsonObject::Parse(LR"({"op":"query","data":{"items":[],"hasMore":false}})");
        emptyHistory.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(g_latestHistoryRequestId)));
        ApplyResponse(winrt::to_string(emptyHistory.Stringify()));
        winrt::check_hresult(g_panel.rows.empty() && g_selectedHash.empty() && !g_historyView.resetOnShow ? S_OK : E_FAIL);
        const auto filtersBeforeEvent = g_latestFiltersRequestId;
        ApplyResponse(R"({"op":"filtersChanged","data":{}})");
        winrt::check_hresult(g_latestFiltersRequestId > filtersBeforeEvent ? S_OK : E_FAIL);
        stage = 19;
        SetQueueViewActive(false);
        SetVisible(true, false, false);
        g_panel.dockMotion->SetVisible(false, true, true);
        winrt::check_hresult(g_panel.dockMotion->Running() ? S_OK : E_FAIL);
        const auto previewForeground = GetForegroundWindow();
        winrt::check_hresult(vpaste_winui_size_preview(true, false));
        RECT settledPreview{};
        winrt::check_bool(GetWindowRect(g_panel.window, &settledPreview));
        winrt::check_hresult(!g_panel.dockMotion->Running() && IsWindowVisible(g_panel.window) &&
            settledPreview.top == g_dockedLayout.y && !g_panel.root.IsHitTestVisible() &&
            // Finishing a hide can relinquish the panel's own foreground, but
            // a preview must never take activation from an external window.
            (previewForeground == g_panel.window || GetForegroundWindow() == previewForeground) ? S_OK : E_FAIL);
        co_await NextNativeFrame(); co_await NextNativeFrame();
        RECT stablePreview{};
        winrt::check_bool(GetWindowRect(g_panel.window, &stablePreview));
        winrt::check_hresult(EqualRect(&settledPreview, &stablePreview) && IsWindowVisible(g_panel.window) ? S_OK : E_FAIL);
        stage = 20;
        const auto beforeDisplayRequests = requests.size();
        WindowProc(g_panel.window, WM_DISPLAYCHANGE, 0, 0);
        winrt::check_hresult(IsWindowVisible(g_panel.window) && !g_panel.root.IsHitTestVisible() &&
            requests.size() > beforeDisplayRequests ? S_OK : E_FAIL);
        auto refreshedPreview = g_dockedLayout;
        ++refreshedPreview.x;
        winrt::check_hresult(vpaste_winui_set_layout(&refreshedPreview));
        winrt::check_hresult(IsWindowVisible(g_panel.window) && !g_layoutPending &&
            !g_panel.root.IsHitTestVisible() ? S_OK : E_FAIL);
        WindowProc(g_panel.window, WM_SETTINGCHANGE, SPI_SETWORKAREA, 0);
        winrt::check_hresult(IsWindowVisible(g_panel.window) && !g_panel.root.IsHitTestVisible() ? S_OK : E_FAIL);
        WindowProc(g_panel.window, WM_DPICHANGED, MAKEWPARAM(144, 144), reinterpret_cast<LPARAM>(&stablePreview));
        winrt::check_hresult(IsWindowVisible(g_panel.window) && !g_panel.root.IsHitTestVisible() ? S_OK : E_FAIL);
        --refreshedPreview.x;
        winrt::check_hresult(vpaste_winui_set_layout(&refreshedPreview));
        winrt::check_hresult(IsWindowVisible(g_panel.window) && !g_layoutPending &&
            !g_panel.root.IsHitTestVisible() ? S_OK : E_FAIL);
        winrt::check_hresult(vpaste_winui_size_preview(false, false));
        winrt::check_hresult(!IsWindowVisible(g_panel.window) ? S_OK : E_FAIL);
        stage = 21;
        std::fprintf(stderr, "WinUI shell: queue geometry\n");
        COLORREF borderColor{};
        if (SUCCEEDED(DwmGetWindowAttribute(queueHandle, DWMWA_BORDER_COLOR, &borderColor, sizeof(borderColor))) &&
            !vpaste::winui::HighContrastEnabled()) {
            winrt::check_hresult(borderColor == DWMWA_COLOR_NONE ? S_OK : E_FAIL);
        }
        winrt::check_hresult(SendMessageW(queueHandle, WM_MOUSEACTIVATE,
            reinterpret_cast<WPARAM>(queueHandle), MAKELPARAM(HTCLIENT, WM_LBUTTONDOWN)) == MA_NOACTIVATE ? S_OK : E_FAIL);
        JsonArray queueItems;
        for (int index = 0; index < 8; ++index) {
            JsonObject item;
            item.Insert(L"hash", JsonValue::CreateStringValue(L"constrained-" + std::to_wstring(index)));
            item.Insert(L"previewText", JsonValue::CreateStringValue(L"Queue layout fixture"));
            queueItems.Append(item);
        }
        JsonObject queueState;
        queueState.Insert(L"revision", JsonValue::CreateNumberValue(1000));
        queueState.Insert(L"items", queueItems);
        g_panel.queueView->SetState(queueState);
        g_panel.queueWindow->Show(1.0, true);
        co_await NextNativeFrame(); co_await NextNativeFrame();
        const auto queueRoot = g_panel.queueView->Root().as<Grid>();
        const auto queueList = queueRoot.Children().GetAt(1).as<ScrollViewer>();
        const auto queueHeader = queueRoot.Children().GetAt(0).as<Grid>();
        const auto queueToolbar = queueHeader.Children().GetAt(2).as<StackPanel>();
        stage = 211;
        const auto queueBackground = queueRoot.Background().try_as<Media::SolidColorBrush>();
        winrt::check_hresult(queueToolbar.Children().Size() == 3 &&
            queueToolbar.Children().GetAt(0).Visibility() == Visibility::Collapsed && queueBackground &&
            queueBackground.Color().A == 255 ? S_OK : E_FAIL);
        for (const auto &command : queueToolbar.Children()) {
            const auto button = command.as<Button>();
            if (button.Visibility() == Visibility::Collapsed) continue;
            const auto area = button.TransformToVisual(queueHeader).TransformBounds({0, 0,
                static_cast<float>(button.ActualWidth()), static_cast<float>(button.ActualHeight())});
            std::fprintf(stderr, "WinUI queue command: bounds=(%.1f,%.1f %.1fx%.1f) header=%.1f\n",
                area.X, area.Y, area.Width, area.Height, queueHeader.ActualWidth());
            winrt::check_hresult(button.IsEnabled() && button.Visibility() == Visibility::Visible &&
                area.Width >= 39 && area.Height >= 39 && area.X >= 0 &&
                area.X + area.Width <= queueHeader.ActualWidth() + 0.5 &&
                OwnsNativePointer(button, true, queueRoot.XamlRoot().Content()) ? S_OK : E_FAIL);
        }
        stage = 21;
        const auto originalListHeight = queueList.ActualHeight();
        RECT fullQueue{};
        winrt::check_bool(GetWindowRect(queueHandle, &fullQueue));
        winrt::check_bool(SetWindowPos(queueHandle, nullptr, 0, 0, fullQueue.right - fullQueue.left,
            (fullQueue.bottom - fullQueue.top) * 3 / 4, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE));
        co_await NextNativeFrame(); co_await NextNativeFrame();
        const auto queueTransform = queueRoot.TransformToVisual(queueRoot.XamlRoot().Content());
        const auto queueOrigin = queueTransform.TransformPoint({0, 0});
        const auto queueAxes = queueTransform.TransformPoint({100, 100});
        const auto scaleX = (queueAxes.X - queueOrigin.X) / 100;
        const auto scaleY = (queueAxes.Y - queueOrigin.Y) / 100;
        const auto shortListHeight = queueList.ActualHeight();
        std::fprintf(stderr, "WinUI constrained queue: scale=%.3f,%.3f list=%.1f original=%.1f\n",
            scaleX, scaleY, shortListHeight, originalListHeight);
        if (artifactFolder) co_await CaptureNativeView(queueRoot, artifactFolder, L"queue-short-work-area.png");
        winrt::check_bool(SetWindowPos(queueHandle, nullptr, fullQueue.left, fullQueue.top,
            fullQueue.right - fullQueue.left, fullQueue.bottom - fullQueue.top, SWP_NOZORDER | SWP_NOACTIVATE));
        winrt::check_hresult(std::abs(scaleX - scaleY) < 0.01 && shortListHeight < originalListHeight ? S_OK : E_FAIL);
        for (const auto density : {0.8, 0.9}) {
            g_panel.queueWindow->Show(density, true);
            co_await NextNativeFrame(); co_await NextNativeFrame();
            const auto transform = queueRoot.TransformToVisual(queueRoot.XamlRoot().Content());
            const auto origin = transform.TransformPoint({0, 0});
            const auto axes = transform.TransformPoint({100, 100});
            std::fprintf(stderr, "WinUI queue density %.2f: scale=%.3f,%.3f root=%.1fx%.1f\n", density,
                (axes.X - origin.X) / 100, (axes.Y - origin.Y) / 100,
                queueRoot.ActualWidth(), queueRoot.ActualHeight());
            winrt::check_hresult(std::abs(axes.X - origin.X - 100 * density) < 0.5 &&
                std::abs(axes.Y - origin.Y - 100 * density) < 0.5 &&
                std::abs(queueRoot.ActualWidth() - vpaste::winui::QueueContentWidth) < 1 &&
                std::abs(queueRoot.ActualHeight() - vpaste::winui::QueueContentHeight) < 1 ? S_OK : E_FAIL);
        }
        g_panel.queueWindow->Hide();
        stage = 22;
        // A focus/selection notification can arrive while XAML releases a
        // retired strip. It must not read the cleared owner or issue a query.
        const auto beforeRetirement = requests.size();
        const auto retiredTabs = std::exchange(g_panel.customTabs, nullptr);
        retiredTabs.SelectedItem(retiredTabs.SelectedItem() ? SelectorBarItem{nullptr}
            : retiredTabs.Items().GetAt(0));
        g_panel.customTabs = retiredTabs;
        const auto retiredFilter = std::exchange(g_panel.filter, nullptr);
        retiredFilter.SelectedItem(retiredFilter.SelectedItem() ? SelectorBarItem{nullptr}
            : retiredFilter.Items().GetAt(0));
        g_panel.filter = retiredFilter;
        winrt::check_hresult(requests.size() == beforeRetirement ? S_OK : E_FAIL);
        stage = 23;
        std::fprintf(stderr, "WinUI continuity: tabs and dock\n");
        SetVisible(true, false, false);
        // This DWM attribute is write-only; exercise OS support without an
        // unsupported getter. Physical review still checks the composed show.
        const BOOL transitionsDisabled = TRUE;
        winrt::check_hresult(DwmSetWindowAttribute(g_panel.window, DWMWA_TRANSITIONS_FORCEDISABLED,
            &transitionsDisabled, sizeof(transitionsDisabled)));
        g_tagIds.clear(); g_tagNames.clear(); g_tabOrder.clear();
        g_selectedTagId = 0; g_selectedTagName.clear(); g_selectedFilterId.clear();
        RebuildTagFilter();
        ApplyFilters(JsonArray::Parse(LR"([{"id":"drag-a","name":"Short"},{"id":"drag-b","name":"A longer tab"},{"id":"drag-c","name":"Last"}])"));
        co_await NextNativeFrame();
        g_panel.root.UpdateLayout();
        const auto stableTab = DynamicTab(L"drag-a");
        const auto stripView = FindHistoryChild<ItemsView>(g_panel.customTabs);
        winrt::check_hresult(stripView && !stripView.ItemTransitionProvider() ? S_OK : E_FAIL);
        RebuildDynamicTabs();
        winrt::check_hresult(stableTab == DynamicTab(L"drag-a") ? S_OK : E_FAIL);
        BeginTabDropPreview(L"drag-a");
        const auto last = g_tabDrop.bounds.back();
        winrt::check_hresult(PreviewTabDrop(L"drag-a", last.X + last.Width) &&
            g_tabDrop.target == L"drag-c" && !g_tabDrop.before &&
            DynamicTab(L"drag-b").Translation().x < 0 && DynamicTab(L"drag-a").Opacity() < 1 ? S_OK : E_FAIL);
        ResetTabDropOffsets();
        winrt::check_hresult(PreviewTabDrop(L"drag-a", last.X + last.Width) ? S_OK : E_FAIL);
        ClearTabDropPreview();
        winrt::check_hresult(DynamicTab(L"drag-b").Translation().x == 0 &&
            DynamicTab(L"drag-a").Opacity() == 1 && g_tabDrop.source.empty() ? S_OK : E_FAIL);
        BeginTabDropPreview(L"drag-c");
        const auto first = g_tabDrop.bounds.front();
        winrt::check_hresult(PreviewTabDrop(L"drag-c", first.X) && g_tabDrop.target == L"drag-a" &&
            g_tabDrop.before && DynamicTab(L"drag-b").Translation().x > 0 ? S_OK : E_FAIL);
        ClearTabDropPreview();

        // Drop/cancel must clear the animation owner, not just its target.
        for (int repeat = 0; repeat < 4; ++repeat) {
            BeginTabDropPreview(repeat % 2 ? L"drag-c" : L"drag-a");
            const auto edge = repeat % 2 ? g_tabDrop.bounds.front().X
                : g_tabDrop.bounds.back().X + g_tabDrop.bounds.back().Width;
            winrt::check_hresult(PreviewTabDrop(g_tabDrop.source, edge) ? S_OK : E_FAIL);
            co_await NextNativeFrame();
            ClearTabDropPreview();
            for (auto const &tab : g_panel.customTabs.Items())
                winrt::check_hresult(!tab.TranslationTransition() && tab.Translation().x == 0 &&
                    tab.Opacity() == 1 && !tab.Resources().HasKey(winrt::box_value(L"VPaste.TabDropAnimation")) ? S_OK : E_FAIL);
            g_tabOrder = repeat % 2 ? std::vector<std::wstring>{L"drag-a", L"drag-b", L"drag-c"}
                : std::vector<std::wstring>{L"drag-c", L"drag-a", L"drag-b"};
            RebuildDynamicTabs(); co_await NextNativeFrame();
            // A real drop occurs with composition transitions in flight. Keep
            // the same source control rather than retiring its visual into an
            // ItemsRepeater recycle pool and constructing a duplicate label.
            winrt::check_hresult(stableTab == DynamicTab(L"drag-a") ? S_OK : E_FAIL);
            std::size_t renderedTabs = 0;
            const std::function<void(DependencyObject)> countTabs = [&](DependencyObject element) {
                if (element.try_as<SelectorBarItem>()) ++renderedTabs;
                for (int i = 0; i < Media::VisualTreeHelper::GetChildrenCount(element); ++i)
                    countTabs(Media::VisualTreeHelper::GetChild(element, i));
            };
            countTabs(g_panel.customTabs);
            winrt::check_hresult(renderedTabs == g_dynamicIds.size() ? S_OK : E_FAIL);
            float end = -1;
            for (auto const &id : g_dynamicIds) {
                const auto tab = DynamicTab(id);
                winrt::check_hresult(OwnsNativePointer(tab, true) ? S_OK : E_FAIL);
                const auto bounds = tab.TransformToVisual(g_panel.customTabs).TransformBounds(
                    {0, 0, static_cast<float>(tab.ActualWidth()), static_cast<float>(tab.ActualHeight())});
                winrt::check_hresult(bounds.Width > 0 && bounds.X >= end - 0.5f ? S_OK : E_FAIL);
                end = bounds.X + bounds.Width;
            }
            if (artifactFolder) co_await CaptureNativeView(g_panel.header, artifactFolder,
                winrt::hstring{L"reorder-settled-" + std::to_wstring(repeat) + L".png"});
        }

        // Exercise the real layout -> toggle path, including a reversal while
        // the previous hide animation still owns a visible HWND.
        for (const bool retain : {false, true}) {
            g_behavior.retainCategory = retain;
            for (int cycle = 0; cycle < 3; ++cycle) {
                g_panel.customTabs.SelectedItem(DynamicTab(L"drag-b"));
                WindowProc(g_panel.window, kHideWindow, 0, 0);
                auto layout = g_dockedLayout;
                winrt::check_hresult(static_cast<HRESULT>(WindowProc(g_panel.window, kSetLayout, 0,
                    reinterpret_cast<LPARAM>(&layout))));
                WindowProc(g_panel.window, kToggleWindow, 0, 0);
                winrt::check_hresult(g_selectedFilterId == (retain ? L"drag-b" : L"") &&
                    (retain || FilterIndex() == 0) ? S_OK : E_FAIL);
                co_await NextNativeFrame();
            }
        }
        g_behavior.retainCategory = false;

        stage = 24;
        std::fprintf(stderr, "WinUI continuity: format badges and retained cards\n");
        // Posted focus work can outlive the active history control. It must
        // neither synchronously force layout nor dereference an unloaded view.
        {
            const auto mounted = g_panel.history;
            g_panel.history = nullptr;
            winrt::check_hresult(static_cast<HRESULT>(WindowProc(g_panel.window, kFocusHistory, 0, 0)));
            g_panel.history = ListView();
            winrt::check_hresult(static_cast<HRESULT>(WindowProc(g_panel.window, kFocusHistory, 0, 0)));
            g_panel.history = mounted;
        }
        {
            const auto callback = g_request;
            g_request = +[](const std::uint8_t *, std::size_t) {
                throw winrt::hresult_invalid_argument(L"Synthetic message-boundary regression");
            };
            const auto status = WindowProc(g_panel.window, kRefreshHistory, 0, 0);
            g_request = callback;
            winrt::check_hresult(status == E_INVALIDARG ? S_OK : E_FAIL);
        }
        const auto result = [&](JsonArray const &items) {
            RequestHistory();
            JsonObject response, data;
            response.Insert(L"op", JsonValue::CreateStringValue(L"query"));
            response.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(g_latestQueryId)));
            data.Insert(L"items", items); response.Insert(L"data", data);
            ApplyResponse(winrt::to_string(response.Stringify()));
        };
        const auto formatItems = JsonArray::Parse(LR"([{"hash":"format-rich","itemType":"Text"},{"hash":"format-gif","itemType":"Image"}])");
        result(formatItems); co_await NextNativeFrame();
        const auto formatCard = [&](wchar_t const *hash, JsonObject data) {
            const auto row = FindCard(hash);
            JsonObject response; response.Insert(L"op", JsonValue::CreateStringValue(L"card"));
            response.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(row->cardRequestId)));
            data.Insert(L"hash", JsonValue::CreateStringValue(hash)); response.Insert(L"data", data);
            ApplyResponse(winrt::to_string(response.Stringify()));
        };
        formatCard(L"format-rich", JsonObject::Parse(LR"({"isRichText":true,"rich":null,"displayText":"Rich format with plain fallback"})"));
        formatCard(L"format-gif", JsonObject::Parse(LR"({"isGif":true,"media":{"isGif":false}})"));
        winrt::check_hresult(FindCard(L"format-rich")->richBadgeFrame.Visibility() == Visibility::Visible &&
            FindCard(L"format-rich")->richFrame.Visibility() == Visibility::Collapsed &&
            FindCard(L"format-gif")->gifBadgeFrame.Visibility() == Visibility::Visible ? S_OK : E_FAIL);
        const auto rich = FindCard(L"format-rich");
        winrt::check_hresult(rich->actions.Children().Size() == 2 &&
            rich->actions.Children().GetAt(0) == rich->pinButton && rich->actions.Children().GetAt(1) == rich->favoriteButton &&
            !FindCard(L"format-rich")->contextMenu &&
            EnsureCardContextMenu(*FindCard(L"format-rich"), L"format-rich") ? S_OK : E_FAIL);
        if (artifactFolder) co_await CaptureNativeView(g_panel.root, artifactFolder, L"format-badges.png");
        const auto cardBounds = [&] {
            std::vector<winrt::Windows::Foundation::Rect> bounds;
            for (auto const &row : g_panel.rows) bounds.push_back(row.surface.TransformToVisual(g_panel.history).TransformBounds(
                {0, 0, static_cast<float>(row.surface.ActualWidth()), static_cast<float>(row.surface.ActualHeight())}));
            return bounds;
        };
        const auto normalBounds = cardBounds();
        ToggleQueueSelectionMode(); co_await NextNativeFrame(); co_await NextNativeFrame();
        g_panel.history.SelectedItems().Append(g_panel.history.Items().GetAt(0));
        co_await NextNativeFrame();
        const auto selectionBounds = cardBounds();
        winrt::check_hresult(normalBounds.size() == selectionBounds.size() ? S_OK : E_FAIL);
        for (std::size_t i = 0; i < normalBounds.size(); ++i) {
            const auto a = normalBounds[i], b = selectionBounds[i];
            winrt::check_hresult(std::abs(a.X - b.X) < 0.5f && std::abs(a.Width - b.Width) < 0.5f &&
                std::abs(a.Height - b.Height) < 0.5f ? S_OK : E_FAIL);
        }
        if (artifactFolder) co_await CaptureNativeView(g_panel.root, artifactFolder, L"queue-selection-cards.png");
        ToggleQueueSelectionMode(); co_await NextNativeFrame();
        const auto retainedSurface = FindCard(L"format-rich")->surface;
        const auto retainedBadge = FindCard(L"format-rich")->richBadge;
        const auto retainedFrame = FindCard(L"format-rich")->frame;
        const auto retainedContainer = g_panel.history.ContainerFromItem(retainedFrame);
        auto unloads = std::make_shared<unsigned>(0);
        retainedFrame.Unloaded([unloads](auto const &, auto const &) { ++*unloads; });
        RequestCardDetails(L"format-rich", true);
        RequestCardDetails(L"format-gif", true);
        const auto retainedImage = FindCard(L"format-gif")->image;
        const auto retainedBitmap = winrt::Microsoft::UI::Xaml::Media::Imaging::BitmapImage{};
        retainedImage.Source(retainedBitmap);
        auto prepended = JsonArray::Parse(LR"([{"hash":"new-copy","itemType":"Text"}])");
        for (auto const &item : formatItems) prepended.Append(item);
        result(prepended); co_await NextNativeFrame();
        winrt::check_hresult(FindCard(L"format-rich")->surface == retainedSurface &&
            FindCard(L"format-rich")->richBadge == retainedBadge &&
            FindCard(L"format-rich")->richBadgeFrame.Visibility() == Visibility::Visible ? S_OK : E_FAIL);
        std::fprintf(stderr, "WinUI retained card: unloads=%u container=%d bitmap=%d\n", *unloads,
            g_panel.history.ContainerFromItem(retainedFrame) == retainedContainer,
            FindCard(L"format-gif")->image.Source() == retainedBitmap);
        winrt::check_hresult(*unloads == 0 && retainedContainer &&
            g_panel.history.ContainerFromItem(retainedFrame) == retainedContainer &&
            FindCard(L"format-gif")->image.Source() == retainedBitmap ? S_OK : E_FAIL);
        formatCard(L"format-rich", JsonObject::Parse(LR"({"isRichText":false})"));
        formatCard(L"format-gif", JsonObject::Parse(LR"({"isGif":false,"media":{"isGif":false}})"));
        winrt::check_hresult(FindCard(L"format-rich")->richBadgeFrame.Visibility() == Visibility::Collapsed &&
            FindCard(L"format-gif")->gifBadgeFrame.Visibility() == Visibility::Collapsed &&
            FindCard(L"format-rich")->detailState == CardDetailState::Ready &&
            FindCard(L"format-gif")->detailState == CardDetailState::Failed &&
            FindCard(L"format-gif")->retryDetails.Visibility() == Visibility::Visible ? S_OK : E_FAIL);

        stage = 259;
        // 1. 验证 LIS 卡片复用算法：30 张卡中第 20 张置顶到第 0 位，仅重建 1 张卡、其余 29 张严格递增复用。
        {
            std::vector<int> promoted;
            promoted.reserve(30);
            promoted.push_back(20);
            for (int i = 0; i < 30; ++i) {
                if (i != 20) promoted.push_back(i);
            }
            const auto plan = ComputeReusableCardPlan(promoted);
            int reused = 0, rebuilt = 0, prevOld = -1;
            for (int oldIdx : plan) {
                if (oldIdx >= 0) {
                    winrt::check_hresult(oldIdx > prevOld ? S_OK : E_FAIL);
                    prevOld = oldIdx;
                    ++reused;
                } else {
                    ++rebuilt;
                }
            }
            winrt::check_hresult(reused == 29 && rebuilt == 1 && plan[0] == -1 ? S_OK : E_FAIL);
        }

        // 2. 验证构建异常强原子性与高亮词强异常安全：异常中断时旧高亮词、旧活控件及列表内容必须纹丝不动。
        const auto validFirst = g_panel.history.Items().GetAt(0);
        const auto validHint = g_panel.rows.front().shortcutHint.Child().as<TextBlock>().Text();
        const auto prevHighlightTerms = g_highlightTerms;
        {
            RequestHistory();
            JsonObject badQuery;
            badQuery.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(g_latestQueryId)));
            badQuery.Insert(L"op", JsonValue::CreateStringValue(L"query"));
            JsonObject badData;
            badData.Insert(L"items", JsonArray::Parse(LR"([{"hash":"uncommitted","itemType":"Text"},null])"));
            badData.Insert(L"highlightTerms", JsonArray::Parse(LR"(["broken-keyword"])"));
            badData.Insert(L"hasMore", JsonValue::CreateBooleanValue(false));
            badQuery.Insert(L"data", badData);
            ApplyResponse(winrt::to_string(badQuery.Stringify()));
        }
        winrt::check_hresult(g_historyFailed && !HistoryRowsCurrent() && g_panel.rows.size() == 3 &&
            g_highlightTerms == prevHighlightTerms &&
            g_panel.history.Items().GetAt(0) == validFirst && g_panel.rows.front().frame == validFirst &&
            g_panel.rows.front().shortcutHint.Child().as<TextBlock>().Text() == validHint ? S_OK : E_FAIL);

        // 3. 验证 queryMore 构建中途异常自愈：不推进全局游标与 hasMore，解除 loading 并标记 pageFailed。
        {
            result(prepended);
            co_await NextNativeFrame();
            g_nextPinned = false;
            g_nextPinnedAt = 0;
            g_nextId = 77;
            g_nextTime = 77000;
            g_hasMore = true;
            g_historyLoading = true;
            g_historyView.pageFailed = false;
            g_historyView.lastAutoCursor = std::tuple<bool, std::uint64_t, std::uint64_t, std::uint64_t>{false, 0, 77000, 77};
            const auto prevRowCount = g_panel.rows.size();
            JsonObject badMore;
            badMore.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(++g_latestHistoryRequestId)));
            badMore.Insert(L"op", JsonValue::CreateStringValue(L"queryMore"));
            JsonObject badMoreData;
            badMoreData.Insert(L"items", JsonArray::Parse(LR"([{"hash":"more-uncommitted","itemType":"Text"},null])"));
            badMoreData.Insert(L"nextPinned", JsonValue::CreateBooleanValue(true));
            badMoreData.Insert(L"nextPinnedAt", JsonValue::CreateNumberValue(999));
            badMoreData.Insert(L"nextId", JsonValue::CreateNumberValue(999));
            badMoreData.Insert(L"nextTime", JsonValue::CreateNumberValue(999999));
            badMoreData.Insert(L"hasMore", JsonValue::CreateBooleanValue(false));
            badMore.Insert(L"data", badMoreData);
            ApplyResponse(winrt::to_string(badMore.Stringify()));
            winrt::check_hresult(!g_historyLoading && g_historyView.pageFailed &&
                !g_historyView.lastAutoCursor.has_value() && g_hasMore && g_panel.more.IsEnabled() &&
                !g_nextPinned && g_nextId == 77 && g_nextTime == 77000 &&
                g_panel.rows.size() == prevRowCount && g_panel.history.Items().Size() == prevRowCount ? S_OK : E_FAIL);
            g_hasMore = false;
            g_historyView.pageFailed = false;
        }

        // 4. 验证 reconciling / projectionDirty 拦截重入，以及脏投影在下一次 query 时触发全量重建恢复。
        {
            const auto idx = std::size_t{0};
            const bool previousRequested = g_panel.cardRequested[idx];
            g_panel.cardRequested[idx] = false;
            g_historyView.reconciling = true;
            RequestRealizedCardDetails(static_cast<int>(idx), g_panel.rows[idx].frame);
            winrt::check_hresult(!g_panel.cardRequested[idx] ? S_OK : E_FAIL);
            g_historyView.reconciling = false;

            const auto dirtyOldFirst = g_panel.rows[0].frame;
            g_historyView.projectionDirty = true;
            RequestRealizedCardDetails(static_cast<int>(idx), g_panel.rows[idx].frame);
            winrt::check_hresult(!g_panel.cardRequested[idx] ? S_OK : E_FAIL);
            g_panel.cardRequested[idx] = previousRequested;

            // 下一次 query 即使返回完全相同的 items，也必须跳过复用并清空重建干净控件树，然后复位 projectionDirty。
            result(prepended);
            co_await NextNativeFrame();
            winrt::check_hresult(!g_historyView.projectionDirty && HistoryRowsCurrent() &&
                g_panel.rows.size() == prepended.Size() &&
                g_panel.history.Items().Size() == prepended.Size() &&
                g_panel.rows[0].frame != dirtyOldFirst &&
                g_panel.history.Items().GetAt(0) == g_panel.rows[0].frame ? S_OK : E_FAIL);
        }

        // 4b. 验证脏态分页重试反例：queryMore 已部分追加 X 后中途异常置 projectionDirty = true，
        //     此时手动 RequestMoreHistory 必须强制转全量 query，投递脏态 queryMore 增量响应必须被拒绝不重复 X 且不清 dirty，
        //     最后经全量 query 重建恢复无重复干净列表。
        {
            // 先正常追加一条 X（模拟半途已追加），再置 projectionDirty = true（模拟 Y 抛错留下脏投影）。
            const auto initialCount = g_panel.rows.size();
            JsonObject partialMore;
            partialMore.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(++g_latestHistoryRequestId)));
            partialMore.Insert(L"op", JsonValue::CreateStringValue(L"queryMore"));
            JsonObject partialData;
            partialData.Insert(L"items", JsonArray::Parse(LR"([{"hash":"partial-x","itemType":"Text","previewText":"Partial X"}])"));
            partialData.Insert(L"hasMore", JsonValue::CreateBooleanValue(true));
            partialMore.Insert(L"data", partialData);
            ApplyResponse(winrt::to_string(partialMore.Stringify()));
            winrt::check_hresult(g_panel.rows.size() == initialCount + 1 &&
                g_panel.history.Items().Size() == initialCount + 1 ? S_OK : E_FAIL);

            g_historyView.projectionDirty = true;
            g_historyView.pageFailed = true;
            g_historyLoading = false;
            g_historyFailed = false;
            g_hasMore = true;
            UpdateHistoryState();
            co_await NextNativeFrame();
            // 1. 旧行交互仍被禁用，但真实“加载更多”按钮在当前查询下保持可见且可点击。
            winrt::check_hresult(!HistoryRowsCurrent() &&
                g_panel.more.Visibility() == Visibility::Visible &&
                g_panel.more.IsEnabled() ? S_OK : E_FAIL);

            // 2. 通过真实 UI 按钮 AutomationPeer::Invoke() 点击，验证仅发出全量 query 绝不发 queryMore。
            static std::vector<std::wstring> capturedOps;
            capturedOps.clear();
            const auto savedCallback = g_request;
            g_request = +[](const std::uint8_t *bytes, std::size_t length) {
                JsonObject parsed;
                if (bytes && length > 0 && JsonObject::TryParse(winrt::to_hstring(std::string_view(reinterpret_cast<const char *>(bytes), length)), parsed)) {
                    capturedOps.emplace_back(parsed.GetNamedString(L"op", L""));
                }
            };
            Automation::Peers::ButtonAutomationPeer{g_panel.more}
                .GetPattern(Automation::Peers::PatternInterface::Invoke)
                .as<Automation::Provider::IInvokeProvider>()
                .Invoke();
            for (int f = 0; f < 10 && capturedOps.empty(); ++f) co_await NextNativeFrame();
            winrt::check_hresult(!capturedOps.empty() && capturedOps.back() == L"query" &&
                std::find(capturedOps.begin(), capturedOps.end(), L"queryMore") == capturedOps.end() &&
                g_historyView.projectionDirty ? S_OK : E_FAIL);

            // 3. 直接投递携带 [partial-x, partial-y] 的脏态 queryMore 增量响应：必须拒绝、不重复追加 X、不清 dirty 并触发全量 query。
            capturedOps.clear();
            const auto countBeforeDirtyMore = g_panel.rows.size();
            JsonObject dirtyMore;
            dirtyMore.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(++g_latestHistoryRequestId)));
            dirtyMore.Insert(L"op", JsonValue::CreateStringValue(L"queryMore"));
            JsonObject dirtyMoreData;
            dirtyMoreData.Insert(L"items", JsonArray::Parse(LR"([{"hash":"partial-x","itemType":"Text","previewText":"Partial X"},{"hash":"partial-y","itemType":"Text","previewText":"Partial Y"}])"));
            dirtyMoreData.Insert(L"hasMore", JsonValue::CreateBooleanValue(false));
            dirtyMore.Insert(L"data", dirtyMoreData);
            ApplyResponse(winrt::to_string(dirtyMore.Stringify()));
            g_request = savedCallback;
            winrt::check_hresult(g_historyView.projectionDirty &&
                g_panel.rows.size() == countBeforeDirtyMore &&
                g_panel.history.Items().Size() == countBeforeDirtyMore &&
                !capturedOps.empty() && capturedOps.back() == L"query" ? S_OK : E_FAIL);

            // 4. 全量 query 重建后必须清除 dirty，且 partial-x 计数为 0 绝无重复。
            result(prepended);
            co_await NextNativeFrame();
            winrt::check_hresult(!g_historyView.projectionDirty && HistoryRowsCurrent() &&
                g_panel.rows.size() == prepended.Size() &&
                g_panel.history.Items().Size() == prepended.Size() &&
                std::count(g_hashes.begin(), g_hashes.end(), L"partial-x") == 0 ? S_OK : E_FAIL);
        }

        // 5. 验证反向重排无同帧重挂（0x80070057）且选中态标题/时间维持本地白字。
        JsonArray reordered;
        for (const auto i : {2u, 1u, 0u}) reordered.Append(prepended.GetAt(i));
        result(reordered);
        co_await NextNativeFrame();
        co_await NextNativeFrame();
        winrt::check_hresult(HistoryRowsCurrent() && g_panel.history.Items().Size() == 3 ? S_OK : E_FAIL);
        for (std::uint32_t i = 0; i < reordered.Size(); ++i) {
            const auto frame = g_panel.rows[i].frame;
            const auto container = g_panel.history.ContainerFromIndex(i).try_as<ListViewItem>();
            winrt::check_hresult(frame.IsLoaded() && container && container.Content() == frame &&
                g_panel.history.Items().GetAt(i) == frame && OwnsNativePointer(g_panel.rows[i].surface) ? S_OK : E_FAIL);
            g_panel.history.SelectedIndex(i);
            co_await NextNativeFrame();
            for (const auto &row : g_panel.rows) {
                const auto title = row.type.Foreground().try_as<Media::SolidColorBrush>();
                const auto time = row.time.Foreground().try_as<Media::SolidColorBrush>();
                winrt::check_hresult(title && time && title.Color() == Rgb(255, 255, 255) &&
                    time.Color() == title.Color() ? S_OK : E_FAIL);
            }
        }
        std::fprintf(stderr, "WinUI continuity: stage 259 LIS/highlight/queryMore/dirty-projection checks passed\n");

        // 6. 复现真机连续 0x80070057 场景：36 张卡片（含已加载富文本与图片）在隐藏态新复制、
        //    选中项被 RemoveAt + InsertAt(0) 提升置顶、以及置顶/取消置顶连续重排时，
        //    不得在选区恢复阶段抛 0x80070057，且不得跳过 ApplyRowTheme 留下透明空白卡片或锁死交互。
        {
            auto makeDeck = [](std::vector<int> const &order, int pinnedId = -1, std::uint64_t bumpedId = 0, std::uint64_t bumpTime = 0) {
                JsonArray arr;
                for (int cid : order) {
                    JsonObject obj;
                    obj.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(1000 + cid)));
                    obj.Insert(L"hash", JsonValue::CreateStringValue(L"repro-" + std::to_wstring(cid)));
                    obj.Insert(L"itemType", JsonValue::CreateStringValue(cid % 3 == 0 ? L"Image" : L"Text"));
                    obj.Insert(L"previewText", JsonValue::CreateStringValue(L"Item " + std::to_wstring(cid)));
                    obj.Insert(L"isRichText", JsonValue::CreateBooleanValue(cid % 3 == 1));
                    obj.Insert(L"pinned", JsonValue::CreateBooleanValue(cid == pinnedId));
                    obj.Insert(L"time", JsonValue::CreateNumberValue(
                        static_cast<double>(cid == static_cast<int>(bumpedId) ? bumpTime : (1700000000000ULL + static_cast<std::uint64_t>(cid) * 1000ULL))));
                    arr.Append(obj);
                }
                return arr;
            };
            std::vector<int> baseOrder(36);
            for (int i = 0; i < 36; ++i) baseOrder[static_cast<std::size_t>(i)] = 36 - i;
            result(makeDeck(baseOrder));
            co_await NextNativeFrame();
            co_await NextNativeFrame();
            // 为前几张已实现卡片注入富文本内容，贴近真机状态。
            for (int i = 0; i < 6; ++i) {
                if (g_panel.rows[static_cast<std::size_t>(i)].isRichText) {
                    const auto h = g_hashes[static_cast<std::size_t>(i)];
                    RequestCardDetails(h, false, true);
                    JsonObject cardResp;
                    cardResp.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(g_panel.rows[static_cast<std::size_t>(i)].cardRequestId)));
                    cardResp.Insert(L"op", JsonValue::CreateStringValue(L"card"));
                    JsonObject cardData;
                    cardData.Insert(L"hash", JsonValue::CreateStringValue(h));
                    cardData.Insert(L"isRichText", JsonValue::CreateBooleanValue(true));
                    cardData.Insert(L"rich", JsonObject::Parse(LR"({"darkCanvas":false,"blocks":[{"runs":[{"text":"Rich cell"}],"rows":[[[{"text":"A"}],[{"text":"B"}]]]}]})"));
                    cardResp.Insert(L"data", cardData);
                    ApplyResponse(winrt::to_string(cardResp.Stringify()));
                }
            }
            co_await NextNativeFrame();
            // 场景 6a：隐藏态（visible=0）新复制插入第 0 位，原选中项移至 index 1。
            g_panel.history.SelectedIndex(0);
            co_await NextNativeFrame();
            SetVisible(false, false, false);
            co_await NextNativeFrame();
            std::vector<int> afterCapture;
            afterCapture.push_back(37);
            for (int i = 0; i < 35; ++i) afterCapture.push_back(baseOrder[static_cast<std::size_t>(i)]);
            result(makeDeck(afterCapture));
            co_await NextNativeFrame();
            std::fprintf(stderr, "WinUI repro 6a (hidden capture): failed=%d current=%d bg0=%d\n",
                g_historyFailed ? 1 : 0, HistoryRowsCurrent() ? 1 : 0,
                g_panel.rows.empty() || !g_panel.rows[0].surface.Background() ? 0 : 1);
            winrt::check_hresult(!g_historyFailed && HistoryRowsCurrent() &&
                !g_panel.rows.empty() && g_panel.rows[0].surface.Background() != nullptr ? S_OK : E_FAIL);

            // 场景 6b：显示面板 + PrepareMainShow（SelectedIndex(-1)）+ 旧卡粘贴更新时间升至第 0 位。
            SetVisible(true, true, false);
            co_await NextNativeFrame();
            g_panel.history.SelectedIndex(3);
            co_await NextNativeFrame();
            PrepareMainShow();
            std::vector<int> afterPaste;
            const int pastedCid = afterCapture[3];
            afterPaste.push_back(pastedCid);
            for (int cid : afterCapture) if (cid != pastedCid) afterPaste.push_back(cid);
            result(makeDeck(afterPaste, -1, static_cast<std::uint64_t>(pastedCid), 1700099999000ULL));
            co_await NextNativeFrame();
            std::fprintf(stderr, "WinUI repro 6b (paste promote): failed=%d current=%d bg0=%d\n",
                g_historyFailed ? 1 : 0, HistoryRowsCurrent() ? 1 : 0,
                g_panel.rows.empty() || !g_panel.rows[0].surface.Background() ? 0 : 1);
            winrt::check_hresult(!g_historyFailed && HistoryRowsCurrent() &&
                !g_panel.rows.empty() && g_panel.rows[0].surface.Background() != nullptr ? S_OK : E_FAIL);

            // 场景 6c：可见态选中第 4 张卡并置顶（原选中项被 RemoveAt 且新卡 InsertAt(0)），再取消置顶移回第 4 位。
            g_panel.history.SelectedIndex(4);
            co_await NextNativeFrame();
            const int pinCid = afterPaste[4];
            g_pendingPinSelection = L"repro-" + std::to_wstring(pinCid);
            std::vector<int> afterPin;
            afterPin.push_back(pinCid);
            for (int cid : afterPaste) if (cid != pinCid) afterPin.push_back(cid);
            result(makeDeck(afterPin, pinCid, static_cast<std::uint64_t>(pastedCid), 1700099999000ULL));
            co_await NextNativeFrame();
            std::fprintf(stderr, "WinUI repro 6c (pin): failed=%d current=%d bg0=%d\n",
                g_historyFailed ? 1 : 0, HistoryRowsCurrent() ? 1 : 0,
                g_panel.rows.empty() || !g_panel.rows[0].surface.Background() ? 0 : 1);
            winrt::check_hresult(!g_historyFailed && HistoryRowsCurrent() &&
                !g_panel.rows.empty() && g_panel.rows[0].surface.Background() != nullptr ? S_OK : E_FAIL);

            g_pendingPinSelection = L"repro-" + std::to_wstring(pinCid);
            result(makeDeck(afterPaste, -1, static_cast<std::uint64_t>(pastedCid), 1700099999000ULL));
            co_await NextNativeFrame();
            co_await NextNativeFrame();
            std::fprintf(stderr, "WinUI repro 6d (unpin): failed=%d staleOpen=%d current=%d bg4=%d sel=%d\n",
                g_historyFailed ? 1 : 0, g_panel.staleHistory.IsOpen() ? 1 : 0, HistoryRowsCurrent() ? 1 : 0,
                g_panel.rows.size() > 4 && g_panel.rows[4].surface.Background() != nullptr ? 1 : 0,
                g_panel.history.SelectedIndex());
            winrt::check_hresult(!g_historyFailed && !g_panel.staleHistory.IsOpen() && HistoryRowsCurrent() &&
                g_panel.rows.size() > 4 && g_panel.rows[4].surface.Background() != nullptr &&
                g_selectedHash == L"repro-" + std::to_wstring(pinCid) &&
                g_panel.history.SelectedIndex() == 4 &&
                g_panel.rows[4].outline.Visibility() == Visibility::Visible ? S_OK : E_FAIL);

            // 场景 6e：先 queryMore 扩充至 42 条，再全量 query 回到 36 条并头部插入新卡（模拟历史分页后重排）。
            {
                JsonObject moreResp;
                moreResp.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(++g_latestHistoryRequestId)));
                moreResp.Insert(L"op", JsonValue::CreateStringValue(L"queryMore"));
                JsonObject moreData;
                moreData.Insert(L"items", makeDeck({101, 102, 103, 104, 105, 106}));
                moreData.Insert(L"hasMore", JsonValue::CreateBooleanValue(true));
                moreResp.Insert(L"data", moreData);
                ApplyResponse(winrt::to_string(moreResp.Stringify()));
                co_await NextNativeFrame();
                g_panel.history.SelectedIndex(40);
                co_await NextNativeFrame();
                std::vector<int> shrunk;
                shrunk.push_back(38);
                for (int i = 0; i < 35; ++i) shrunk.push_back(afterPaste[static_cast<std::size_t>(i)]);
                result(makeDeck(shrunk, -1, static_cast<std::uint64_t>(pastedCid), 1700099999000ULL));
                co_await NextNativeFrame();
                std::fprintf(stderr, "WinUI repro 6e (post-queryMore shrink): failed=%d current=%d bg0=%d\n",
                    g_historyFailed ? 1 : 0, HistoryRowsCurrent() ? 1 : 0,
                    g_panel.rows.empty() || !g_panel.rows[0].surface.Background() ? 0 : 1);
                winrt::check_hresult(!g_historyFailed && HistoryRowsCurrent() &&
                    !g_panel.rows.empty() && g_panel.rows[0].surface.Background() != nullptr ? S_OK : E_FAIL);
            }
        }

        // Repeated prepend/reorder/delete with long content must not stretch a
        // realized container or leave an empty slot between fixed-width cards.
        for (int cycle = 0; cycle < 8; ++cycle) {
            JsonArray cards;
            for (int index = 0; index < 36; ++index) {
                JsonObject card;
                card.Insert(L"hash", JsonValue::CreateStringValue(L"gap-" + std::to_wstring((index + cycle) % 40)));
                card.Insert(L"itemType", JsonValue::CreateStringValue(L"Text"));
                card.Insert(L"previewText", JsonValue::CreateStringValue(winrt::hstring{std::wstring(500, L'W')}));
                cards.Append(card);
            }
            if (g_panel.historyScroll) {
                HistoryViewportInput();
                g_panel.historyScroll.ChangeView(winrt::box_value((cycle % 3) * (kCardWidth + 16) * 6).as<winrt::Windows::Foundation::IReference<double>>(),
                    nullptr, nullptr, true);
                co_await NextNativeFrame();
            }
            result(cards);
            WindowProc(g_panel.window, kFocusHistory, 0, 0);
            co_await NextNativeFrame();
            FrameworkElement previous{nullptr};
            unsigned realized = 0;
            for (std::uint32_t index = 0; index < cards.Size(); ++index) {
                const auto container = g_panel.history.ContainerFromIndex(index).try_as<FrameworkElement>();
                if (!container || !container.IsLoaded()) continue;
                const auto frame = g_panel.rows[index].frame;
                const auto bounds = frame.TransformToVisual(g_panel.history).TransformBounds(
                    {0, 0, static_cast<float>(frame.ActualWidth()), static_cast<float>(frame.ActualHeight())});
                // Recycled cached containers can remain loaded at WinUI's
                // offscreen parking coordinates. Check the actual viewport.
                if (bounds.X + bounds.Width <= 0 || bounds.X >= g_panel.history.ActualWidth()) continue;
                if (std::abs(bounds.Width - (kCardWidth + 16)) >= 1)
                    std::fprintf(stderr, "WinUI card width: cycle=%d index=%u width=%.1f\n", cycle, index, bounds.Width);
                winrt::check_hresult(std::abs(bounds.Width - (kCardWidth + 16)) < 1 ? S_OK : E_FAIL);
                if (previous) {
                    const auto left = previous.TransformToVisual(g_panel.history).TransformPoint({0, 0});
                    if (std::abs(bounds.X - left.X - (kCardWidth + 16)) >= 1)
                        std::fprintf(stderr, "WinUI card gap: cycle=%d index=%u left=%.1f previous=%.1f delta=%.1f\n",
                            cycle, index, bounds.X, left.X, bounds.X - left.X);
                    winrt::check_hresult(std::abs(bounds.X - left.X - (kCardWidth + 16)) < 1 ? S_OK : E_FAIL);
                }
                previous = frame; ++realized;
            }
            std::fprintf(stderr, "WinUI card geometry: cycle=%d realized=%u offset=%.1f\n", cycle, realized,
                g_panel.historyScroll ? g_panel.historyScroll.HorizontalOffset() : -1);
            winrt::check_hresult(realized >= 2 ? S_OK : E_FAIL);
        }

        stage = 260;
        {
        JsonArray files;
        for (int index = 0; index < 36; ++index) {
            auto fileCard = JsonObject::Parse(LR"({"itemType":"File","previewText":"Synthetic report.pdf","tags":[]})");
            fileCard.Insert(L"hash", JsonValue::CreateStringValue(L"focus-file-" + std::to_wstring(index)));
            fileCard.Insert(L"appSource", JsonValue::CreateStringValue(L"Synthetic source app"));
            files.Append(fileCard);
        }
        result(files); co_await NextNativeFrame();
        const auto file = JsonObject::Parse(LR"({"exists":true,"path":"report.pdf","secondary":"","fullPath":"C:/synthetic/report.pdf","label":"PDF","light":{"name":"pdf-light","asset":"pdf"},"dark":{"name":"pdf-dark","asset":"pdf"}})");
        WindowProc(g_panel.window, kSetTheme, 1, 0);
        // Load through the viewport/detail route before measuring loaded-card
        // focus changes. An unvisited container legitimately requests details
        // the first time it is realized; that is not a focus-triggered reload.
        for (std::size_t index = 0; index < g_panel.rows.size(); ++index) {
            g_panel.history.ScrollIntoView(g_panel.rows[index].frame);
            co_await NextNativeFrame();
            winrt::check_hresult(g_panel.rows[index].cardRequestId && g_panel.cardRequested[index] ? S_OK : E_FAIL);
            JsonObject detail; detail.Insert(L"filePresentation", file);
            formatCard(g_hashes[index].c_str(), detail);
        }
        g_panel.history.ScrollIntoView(g_panel.rows.front().frame);
        co_await NextNativeFrame();
        for (auto const &row : g_panel.rows) winrt::check_hresult(!ToolTipService::GetToolTip(row.surface) &&
            !ToolTipService::GetToolTip(row.sourceFrame) && !Automation::AutomationProperties::GetHelpText(row.surface).empty() ? S_OK : E_FAIL);
        // Replay only the former focus-triggered restyle; no real user profile
        // or live capture is involved. Wall times are diagnostic, not gates.
        vpaste::winui::RecordNativeResources("file-focus-before-selection");
        std::vector<UIElement> artwork;
        for (auto const &row : g_panel.rows) artwork.push_back(row.filePresentation.Child());
        const auto cardRequests = [&] {
            return std::count_if(requests.begin(), requests.end(), [](auto const &bytes) {
                return JsonObject::Parse(winrt::to_hstring(bytes)).GetNamedString(L"op") == L"card";
            });
        };
        const auto requestCount = cardRequests();
        const auto steadyBuilds = g_filePresentationBuilds;
        const auto steadyStart = std::chrono::steady_clock::now();
        for (int step = 0; step < 12; ++step) {
            g_panel.history.SelectedIndex((step + 1) % 12);
            WindowProc(g_panel.window, kSetTheme, 1, 0);
        }
        const auto steadyMs = std::chrono::duration<double, std::milli>(std::chrono::steady_clock::now() - steadyStart).count();
        for (std::size_t index = 0; index < g_panel.rows.size(); ++index) {
            if (g_panel.rows[index].filePresentation.Child() != artwork[index])
                std::fprintf(stderr, "WinUI file-focus: artwork replaced at index=%zu\n", index);
            winrt::check_hresult(g_panel.rows[index].filePresentation.Child() == artwork[index] ? S_OK : E_FAIL);
        }
        std::fprintf(stderr, "WinUI file-focus: retainedBuilds=%llu additionalCardRequests=%lld\n",
            static_cast<unsigned long long>(g_filePresentationBuilds - steadyBuilds),
            static_cast<long long>(cardRequests() - requestCount));
        winrt::check_hresult(g_filePresentationBuilds == steadyBuilds && cardRequests() == requestCount ? S_OK : E_FAIL);
        vpaste::winui::RecordNativeResources("file-focus-after-retained-selection");
        artwork.clear();
        const auto legacyStart = std::chrono::steady_clock::now();
        const auto legacyBuilds = g_filePresentationBuilds;
        for (int step = 0; step < 12; ++step) {
            g_panel.history.SelectedIndex(step);
            for (auto &row : g_panel.rows) row.filePresentationDark.reset();
            ApplyRowTheme();
        }
        const auto legacyMs = std::chrono::duration<double, std::milli>(std::chrono::steady_clock::now() - legacyStart).count();
        winrt::check_hresult(g_filePresentationBuilds - legacyBuilds == 12 * 36 ? S_OK : E_FAIL);
        for (int frame = 0; frame < 6; ++frame) co_await NextNativeFrame();
        vpaste::winui::RecordNativeResources("file-focus-after-replayed-restyle");
        std::fprintf(stderr, "WinUI file-focus benchmark: rows=36 moves=12 replayedRestyleBuilds=432 replayedMs=%.2f retainedBuilds=0 retainedMs=%.2f\n", legacyMs, steadyMs);
        const auto themeBuilds = g_filePresentationBuilds;
        stage = 261;
        WindowProc(g_panel.window, kSetTheme, 2, 0); co_await NextNativeFrame();
        winrt::check_hresult(g_filePresentationBuilds == themeBuilds + 36 &&
            winrt::unbox_value<winrt::hstring>(g_panel.rows.front().filePresentation.Child().as<FrameworkElement>().Tag()) == L"pdf-dark" ? S_OK : E_FAIL);
        ApplyRowTheme();
        winrt::check_hresult(g_filePresentationBuilds == themeBuilds + 36 ? S_OK : E_FAIL);
        // Explicitly refreshed detail still replaces changed art; unchanged
        // focus and repeated theme messages must never suppress that path.
        RequestCardDetails(L"focus-file-0", true);
        const auto changed = JsonObject::Parse(file.Stringify());
        changed.SetNamedValue(L"path", JsonValue::CreateStringValue(L"report.pdf"));
        changed.SetNamedValue(L"secondary", JsonValue::CreateStringValue(L""));
        changed.SetNamedValue(L"fullPath", JsonValue::CreateStringValue(L"C:/synthetic/report.pdf"));
        changed.GetNamedObject(L"dark").SetNamedValue(L"name", JsonValue::CreateStringValue(L"pdf-updated"));
        JsonObject detail; detail.Insert(L"filePresentation", changed);
        formatCard(L"focus-file-0", detail);
        winrt::check_hresult(g_filePresentationBuilds == themeBuilds + 37 &&
            winrt::unbox_value<winrt::hstring>(g_panel.rows.front().filePresentation.Child().as<FrameworkElement>().Tag()) == L"pdf-updated" ? S_OK : E_FAIL);
        WindowProc(g_panel.window, kSetTheme, 1, 0);
        artwork.clear(); result(JsonArray{});
        for (int frame = 0; frame < 3; ++frame) co_await NextNativeFrame();
        vpaste::winui::RecordNativeResources("file-focus-after-clear");
        }

        stage = 262;
        {
        WindowProc(g_panel.window, kSetLanguage, true, 0);
        ApplyFilters(JsonArray::Parse(LR"([{"id":"delete-filter","name":"Work","filter":{}}])"));
        g_tagIds = {9}; g_tagNames = {L"Work"}; RebuildTagFilter();
        co_await NextNativeFrame();
        for (auto const &tab : {g_panel.filter.Items().GetAt(0), g_panel.filter.Items().GetAt(1), DynamicTab(RecordTabId(9))}) {
            winrt::check_hresult(!ToolTipService::GetToolTip(tab) && !tab.Text().empty() &&
                VisualStateManager::GoToState(tab, L"UnselectedPointerOver", false) &&
                VisualStateManager::GoToState(tab, L"UnselectedPressed", false) &&
                VisualStateManager::GoToState(tab, L"SelectedPointerOver", false) &&
                VisualStateManager::GoToState(tab, L"SelectedPressed", false) &&
                VisualStateManager::GoToState(tab,
                    tab == g_panel.filter.SelectedItem() || tab == g_panel.customTabs.SelectedItem()
                        ? L"SelectedNormal" : L"UnselectedNormal", false) ? S_OK : E_FAIL);
        }
        stage = 2621;
        const auto deletes = [&] {
            return std::count_if(requests.begin(), requests.end(), [](auto const &bytes) {
                const auto op = JsonObject::Parse(winrt::to_hstring(bytes)).GetNamedString(L"op");
                return op == L"filtersDelete" || op == L"recordTagDelete";
            });
        };
        const auto findButton = [&](auto const &self, DependencyObject const &element, wchar_t const *name) -> Button {
            if (auto button = element.try_as<Button>(); button && button.Name() == name) return button;
            for (int index = 0; index < Media::VisualTreeHelper::GetChildrenCount(element); ++index)
                if (const auto button = self(self, Media::VisualTreeHelper::GetChild(element, index), name)) return button;
            return nullptr;
        };
        const auto invoke = [](Button const &button) {
            winrt::check_hresult(button ? S_OK : E_FAIL);
            Automation::Peers::FrameworkElementAutomationPeer::CreatePeerForElement(button)
                .GetPattern(Automation::Peers::PatternInterface::Invoke).as<Automation::Provider::IInvokeProvider>().Invoke();
        };
        const auto waitClosed = [&]() -> winrt::Windows::Foundation::IAsyncAction {
            for (int frame = 0; frame < 90 && g_deleteConfirmationOpen; ++frame) co_await NextNativeFrame();
            winrt::check_hresult(!g_deleteConfirmationOpen && !g_panel.deletionDialog ? S_OK : E_FAIL);
        };
        for (bool record : {false, true}) {
            const auto id = record ? RecordTabId(9) : L"delete-filter";
            const auto count = deletes();
            const auto before = requests.size();
            (void)ConfirmDeleteTab(id);
            const auto canceled = g_panel.deletionDialog;
            winrt::check_hresult(canceled ? S_OK : E_FAIL);
            co_await AwaitNativeLoaded(canceled);
            (void)ConfirmDeleteTab(id);
            winrt::check_hresult(g_panel.deletionDialog == canceled && deletes() == count &&
                canceled.DefaultButton() == ContentDialogButton::Close &&
                winrt::unbox_value<winrt::hstring>(canceled.Title()) == L"Delete Tab" &&
                std::wstring{winrt::unbox_value<winrt::hstring>(canceled.Content())}.find(L"History records will be kept.") != std::wstring::npos ? S_OK : E_FAIL);
            for (std::size_t index = before; index < requests.size(); ++index)
                winrt::check_hresult(JsonObject::Parse(winrt::to_hstring(requests[index])).GetNamedString(L"op") != L"filterSources" ? S_OK : E_FAIL);
            invoke(findButton(findButton, canceled, L"CloseButton")); co_await waitClosed();
            winrt::check_hresult(deletes() == count ? S_OK : E_FAIL);
            stage = 2622;
            for (bool fail : {true, false}) {
                (void)ConfirmDeleteTab(id);
                const auto dialog = g_panel.deletionDialog;
                co_await AwaitNativeLoaded(dialog);
                invoke(findButton(findButton, dialog, L"PrimaryButton")); co_await waitClosed();
                winrt::check_hresult(g_tabDeleteRequest ? S_OK : E_FAIL);
                const auto pendingDeleteId = g_tabDeleteRequest;
                const auto requestBytes = std::find_if(requests.begin(), requests.end(), [&](auto const &bytes) {
                    return static_cast<std::uint64_t>(JsonObject::Parse(winrt::to_hstring(bytes)).GetNamedNumber(L"id", 0)) == pendingDeleteId;
                });
                winrt::check_hresult(requestBytes != requests.end() ? S_OK : E_FAIL);
                const auto request = JsonObject::Parse(winrt::to_hstring(*requestBytes));
                winrt::check_hresult((record ? request.GetNamedNumber(L"tagId") == 9 : request.GetNamedString(L"tabId") == id) ? S_OK : E_FAIL);
                (void)ConfirmDeleteTab(id);
                winrt::check_hresult(!g_panel.deletionDialog && g_tabDeleteRequest == pendingDeleteId ? S_OK : E_FAIL);
                JsonObject reply; reply.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(pendingDeleteId)));
                reply.Insert(L"op", request.GetNamedValue(L"op")); reply.Insert(L"data", JsonObject{});
                if (fail) reply.Insert(L"error", JsonValue::CreateStringValue(L"Synthetic delete failure"));
                ApplyResponse(winrt::to_string(reply.Stringify()));
                stage = 2623;
                winrt::check_hresult(!g_tabDeleteRequest && (!fail || (g_panel.feedback.IsOpen() &&
                    g_panel.feedback.Message() == L"Synthetic delete failure")) ? S_OK : E_FAIL);
            }
            winrt::check_hresult(deletes() == count + 2 ? S_OK : E_FAIL);
        }
        stage = 263;
        const auto count = deletes();
        (void)ConfirmDeleteTab(L"delete-filter");
        const auto retired = g_panel.deletionDialog;
        co_await AwaitNativeLoaded(retired);
        ApplyResponse(R"({"op":"historyReset","data":{}})");
        for (int frame = 0; frame < 30; ++frame) co_await NextNativeFrame();
        winrt::check_hresult(!g_panel.deletionDialog && !g_deleteConfirmationOpen && deletes() == count ? S_OK : E_FAIL);
        }

        stage = 25;
        std::fprintf(stderr, "WinUI continuity: native tutorial in the dock\n");
        {
        using namespace winrt::Microsoft::UI::Xaml::Controls;
        winrt::Windows::Storage::StorageFolder guideArtifacts{nullptr};
        wchar_t guidePath[MAX_PATH]{};
        const auto guidePathLength = GetEnvironmentVariableW(L"VPASTE_WINUI_AUXILIARY_ARTIFACT_DIR", guidePath, MAX_PATH);
        if (guidePathLength > 0 && guidePathLength < MAX_PATH)
            guideArtifacts = co_await winrt::Windows::Storage::StorageFolder::GetFolderFromPathAsync(guidePath);
        ApplyResponse(R"({"op":"nativeTutorialOpen","data":{"session":105,"ready":true,"preview":true,"mac":false,"shortcut":"Alt + V","items":[{"id":"tutorial-filter-text","name":"Text","filter":{"itemType":"Text"}}],
            "filters":[{"id":"text","name":"Text","enabled":true},{"id":"image","name":"Image","enabled":false},
                       {"id":"link","name":"Link","enabled":true},{"id":"file","name":"File","enabled":true},{"id":"color","name":"Color","enabled":false}],"error":""}})");
        stage = 251;
        winrt::check_hresult(g_panel.onboarding && g_panel.onboarding->Session() == 105 ? S_OK : E_FAIL);
        const auto guide = g_panel.onboarding->Root();
        co_await AwaitNativeLoaded(guide);
        winrt::check_hresult(guide.XamlRoot() == g_panel.history.XamlRoot() &&
            g_panel.history.Opacity() == 0 && !g_panel.header.IsHitTestVisible() && g_panel.root.IsHitTestVisible() ? S_OK : E_FAIL);
        stage = 252;
        g_panel.root.UpdateLayout();
        co_await NextNativeFrame();
        const auto bounds = guide.TransformToVisual(g_panel.root).TransformBounds({0, 0,
            static_cast<float>(guide.ActualWidth()), static_cast<float>(guide.ActualHeight())});
        const auto history = g_panel.history.TransformToVisual(g_panel.root).TransformPoint({0, 0});
        std::fprintf(stderr, "WinUI tutorial layout: guide=(%.1f,%.1f %.1fx%.1f) history=(%.1f,%.1f)\n",
            bounds.X, bounds.Y, bounds.Width, bounds.Height, history.X, history.Y);
        winrt::check_hresult(std::abs(bounds.Y - history.Y) < 2 && bounds.Width > 0 && bounds.Height > 0 ? S_OK : E_FAIL);
        const auto tutorialPage = [&] {
            return guide.as<ContentControl>().Content().as<ScrollViewer>().Content().as<Grid>();
        };
        const auto welcome = tutorialPage().Children().GetAt(0).as<StackPanel>();
        const auto wide = guide.ActualWidth() > 900;
        winrt::check_hresult(welcome.Orientation() == (wide ? Orientation::Horizontal : Orientation::Vertical) &&
            welcome.Children().GetAt(0).as<Grid>().Children().GetAt(0).as<Image>().Height() == 118 &&
            welcome.Children().GetAt(1).as<StackPanel>().Children().GetAt(2).as<Border>().Width() == 86 ? S_OK : E_FAIL);
        if (guideArtifacts) co_await CaptureNativeView(guide, guideArtifacts, L"guide-welcome.png");
        stage = 2521;
        ApplyResponse(R"({"op":"nativeTutorialClose","data":{"session":104}})");
        winrt::check_hresult(g_panel.onboarding && g_panel.onboarding->Root() == guide ? S_OK : E_FAIL);
        SetVisible(false, false, false);
        stage = 253;
        co_await NextNativeFrame();
        winrt::check_hresult(!IsWindowVisible(g_panel.window) && g_panel.onboarding->Root() == guide ? S_OK : E_FAIL);
        SetVisible(true, false, false);
        stage = 254;
        co_await NextNativeFrame();
        winrt::check_hresult(IsWindowVisible(g_panel.window) && g_panel.onboarding->Root() == guide &&
            !g_panel.history.IsHitTestVisible() ? S_OK : E_FAIL);
        stage = 2541;
        auto filter = FindHistoryChild<ToggleSwitch>(guide);
        const auto filtersDeadline = std::chrono::steady_clock::now() + std::chrono::seconds(5);
        while (!filter && std::chrono::steady_clock::now() < filtersDeadline) {
            co_await NextNativeFrame();
            filter = FindHistoryChild<ToggleSwitch>(guide);
        }
        winrt::check_hresult(filter ? S_OK : HRESULT_FROM_WIN32(ERROR_TIMEOUT));
        const auto choices = tutorialPage().Children().GetAt(1).as<Grid>();
        const auto centeredGuide = [&] {
            const auto page = tutorialPage();
            const auto left = page.TransformToVisual(guide).TransformPoint({0, 0}).X;
            return std::abs(2 * left + page.ActualWidth() - guide.ActualWidth()) < 2;
        };
        const auto switchesFit = [&] {
            constexpr bool enabled[]{true, false, true, true, false};
            for (std::uint32_t i = 0; i < choices.Children().Size(); ++i) {
                const auto tile = choices.Children().GetAt(i).as<Border>();
                const auto control = FindHistoryChild<ToggleSwitch>(tile);
                if (!control || control.IsOn() != enabled[i] ||
                    control.ReadLocalValue(FrameworkElement::StyleProperty()) != DependencyProperty::UnsetValue() ||
                    control.ActualWidth() < 40 ||
                    control.ActualWidth() > tile.ActualWidth() || !control.IsHitTestVisible() || !control.IsTabStop()) return false;
            }
            return true;
        };
        // Rendering event counts are refresh-rate dependent. Observe the
        // settled geometry and the loaded switch templates before measuring.
        while ((!centeredGuide() || !switchesFit()) && std::chrono::steady_clock::now() < filtersDeadline)
            co_await NextNativeFrame();
        winrt::check_hresult(filter && filter.IsOn() && choices.Children().Size() == 5 &&
            choices.ColumnDefinitions().Size() == (wide ? 5u : 0u) &&
            Grid::GetColumn(choices) == (wide ? 1 : 0) && centeredGuide() && switchesFit() ? S_OK : E_FAIL);
        if (wide) {
            stage = 25414;
            guide.Width(640); guide.UpdateLayout(); co_await NextNativeFrame();
            winrt::check_hresult(choices.RowDefinitions().Size() == 5 &&
                Grid::GetColumn(choices) == 0 && filter.IsOn() && centeredGuide() && switchesFit() ? S_OK : E_FAIL);
            stage = 25415;
            guide.Width(1320); guide.UpdateLayout(); co_await NextNativeFrame();
            winrt::check_hresult(choices.ColumnDefinitions().Size() == 5 &&
                std::abs(tutorialPage().ActualWidth() - 1080) < 2 && centeredGuide() ? S_OK : E_FAIL);
            guide.ClearValue(FrameworkElement::WidthProperty()); guide.UpdateLayout(); co_await NextNativeFrame();
            winrt::check_hresult(choices.ColumnDefinitions().Size() == 5 && Grid::GetColumn(choices) == 1 ? S_OK : E_FAIL);
        }
        if (guideArtifacts) co_await CaptureNativeView(guide, guideArtifacts, L"guide-filters.png");
        stage = 25411;
        winrt::Microsoft::UI::Xaml::Automation::Peers::FrameworkElementAutomationPeer::CreatePeerForElement(filter)
            .GetPattern(winrt::Microsoft::UI::Xaml::Automation::Peers::PatternInterface::Toggle)
            .as<winrt::Microsoft::UI::Xaml::Automation::Provider::IToggleProvider>().Toggle();
        co_await NextNativeFrame();
        const auto lastPayload = [&](std::wstring_view op) {
            for (auto message = requests.rbegin(); message != requests.rend(); ++message) {
                auto value = JsonObject::Parse(winrt::to_hstring(*message));
                if (value.GetNamedString(L"op") == op) return value;
            }
            return JsonObject{nullptr};
        };
        const auto toggle = lastPayload(L"tutorialToggle");
        winrt::check_hresult(toggle && toggle.GetNamedString(L"filter") == L"text" &&
            !toggle.GetNamedBoolean(L"enabled") && toggle.GetNamedNumber(L"session") == 105 ? S_OK : E_FAIL);
        stage = 25412;
        const auto invokeGuideAction = [&](wchar_t const *label) {
            const auto content = tutorialPage();
            const auto action = content.Children().GetAt(content.Children().Size() - 1).as<Button>();
            winrt::check_hresult(Grid::GetColumn(action) == (wide ? 2 : 0) && action.MinHeight() == 44 ? S_OK : E_FAIL);
            winrt::check_hresult(winrt::unbox_value<winrt::hstring>(action.Content()) == label ? S_OK : E_FAIL);
            winrt::Microsoft::UI::Xaml::Automation::Peers::ButtonAutomationPeer(action)
                .GetPattern(winrt::Microsoft::UI::Xaml::Automation::Peers::PatternInterface::Invoke)
                .as<winrt::Microsoft::UI::Xaml::Automation::Provider::IInvokeProvider>().Invoke();
        };
        invokeGuideAction(L"Next");
        auto practice = lastPayload(L"tutorialDemo");
        for (int frame = 0; frame < 15 && (!practice || !practice.GetNamedBoolean(L"enabled")); ++frame) {
            co_await NextNativeFrame();
            practice = lastPayload(L"tutorialDemo");
        }
        winrt::check_hresult(practice && practice.GetNamedBoolean(L"enabled") ? S_OK : E_FAIL);
        stage = 25413;
        co_await NextNativeFrame();
        // The shipped shortcut SVG already owns the illustrated surface.
        const auto shortcutStage = tutorialPage().Children().GetAt(1).as<Grid>();
        const auto illustration = shortcutStage.Children().GetAt(0).try_as<Image>();
        winrt::check_hresult(illustration && illustration.Source() && illustration.Height() == 162 &&
            shortcutStage.Children().GetAt(1).try_as<Grid>() ? S_OK : E_FAIL);
        if (guideArtifacts) co_await CaptureNativeView(guide, guideArtifacts, L"guide-shortcut.png");
        invokeGuideAction(L"Finish");
        for (int frame = 0; frame < 15 && !lastPayload(L"tutorialFinish"); ++frame) co_await NextNativeFrame();
        winrt::check_hresult(lastPayload(L"tutorialFinish") && !guide.as<ContentControl>().Content() ? S_OK : E_FAIL);
        ApplyResponse(R"({"op":"nativeTutorialClose","data":{"session":105}})");
        stage = 255;
        winrt::check_hresult(!g_panel.onboarding && !g_tutorialPreviewFilters &&
            g_panel.header.IsHitTestVisible() && g_panel.history.IsHitTestVisible() && g_panel.history.Opacity() == 1 ? S_OK : E_FAIL);

        stage = 256;
        ApplyResponse(R"({"op":"nativeTutorialOpen","data":{"session":106,"ready":true,"preview":true,"mac":true,
            "shortcut":"Option + V","items":[],"filters":[],"error":"",
            "permissions":{"background":{"done":true},"paste":{"done":true}}}})");
        winrt::check_hresult(g_panel.onboarding && g_panel.onboarding->Session() == 106 ? S_OK : E_FAIL);
        const auto macGuide = g_panel.onboarding->Root();
        Grid permissionPage{nullptr};
        const auto permissionsDeadline = std::chrono::steady_clock::now() + std::chrono::seconds(5);
        do {
            const auto page = macGuide.as<ContentControl>().Content().as<ScrollViewer>().Content().as<Grid>();
            if (page.Children().Size() >= 4) { permissionPage = page; break; }
            co_await NextNativeFrame();
        } while (std::chrono::steady_clock::now() < permissionsDeadline);
        winrt::check_hresult(permissionPage && permissionPage.Children().GetAt(1).as<Grid>().Children().Size() == 2 ?
            S_OK : E_FAIL);
        const auto permissions = permissionPage.Children().GetAt(1).as<Grid>();
        for (auto const &element : permissions.Children()) {
            const auto image = element.as<Border>().Child().as<Grid>().Children().GetAt(0).as<Border>()
                .Child().as<Grid>().Children().GetAt(0).as<Image>();
            winrt::check_hresult(image.Source() && image.Height() == 92 ? S_OK : E_FAIL);
        }
        if (guideArtifacts) co_await CaptureNativeView(macGuide, guideArtifacts, L"guide-permissions.png");
        ApplyResponse(R"({"op":"nativeTutorialClose","data":{"session":106}})");
        }
        co_await vpaste::winui::TestCardPreviewControls(g_panel.root, stage);
        co_await CheckQueueDirectExit(requests, stage);
        co_await TestGifCardPreviewPr1Regressions(requests, stage);
        completion->set_value({S_OK, stage});
    } catch (winrt::hresult_error const &error) {
        std::fprintf(stderr, "WinUI shell stage %u: %ls\n", stage, error.message().c_str());
        completion->set_value({error.code(), stage});
    } catch (...) { completion->set_value({winrt::to_hresult(), stage}); }
}

winrt::Windows::Foundation::IAsyncAction TestGifCardPreviewPr1Regressions(
    std::vector<std::string> &requests, std::uint32_t &stage) {
    using namespace winrt::Microsoft::UI::Xaml;
    using namespace winrt::Microsoft::UI::Xaml::Controls;
    using namespace winrt::Windows::Data::Json;
    const auto sendQuery = [](JsonObject queryPayload) {
        RequestHistory();
        queryPayload.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(g_latestHistoryRequestId)));
        ApplyResponse(winrt::to_string(queryPayload.Stringify()));
    };
    const auto sendCard = [](const wchar_t *hash, std::uint64_t reqId, JsonObject data) {
        data.Insert(L"hash", JsonValue::CreateStringValue(hash));
        JsonObject response;
        response.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(reqId)));
        response.Insert(L"op", JsonValue::CreateStringValue(L"card"));
        response.Insert(L"data", data);
        ApplyResponse(winrt::to_string(response.Stringify()));
    };
    const auto hasCardRequestFor = [&](std::size_t fromIndex, const wchar_t *targetHash) {
        for (std::size_t i = fromIndex; i < requests.size(); ++i) {
            const auto parsed = JsonObject::Parse(winrt::to_hstring(requests[i]));
            if (parsed.GetNamedString(L"op", L"") == L"card" &&
                parsed.GetNamedString(L"hash", L"") == targetHash) {
                return true;
            }
        }
        return false;
    };

    // 准备隔离临时 PNG 对照样本（作用域退出自动删除）；3405 优先消费 Rust media_resources 真实生成的双帧 GIF 静态 PNG 海报。
    wchar_t tempDirectory[MAX_PATH]{}, pngPath[MAX_PATH]{};
    const auto tempLength = GetTempPathW(MAX_PATH, tempDirectory);
    winrt::check_bool(tempLength > 0 && tempLength < MAX_PATH);
    winrt::check_bool(GetTempFileNameW(tempDirectory, L"vpp", 0, pngPath));
    struct ScopedTempFile {
        std::wstring path;
        ~ScopedTempFile() { (void)DeleteFileW(path.c_str()); }
    } removePng{pngPath};
    {
        const auto file = co_await winrt::Windows::Storage::StorageFile::GetFileFromPathAsync(pngPath);
        const auto stream = co_await file.OpenAsync(winrt::Windows::Storage::FileAccessMode::ReadWrite);
        const auto encoder = co_await winrt::Windows::Graphics::Imaging::BitmapEncoder::CreateAsync(
            winrt::Windows::Graphics::Imaging::BitmapEncoder::PngEncoderId(), stream);
        // 写入不透明纯红像素（BGRA: 0, 0, 255, 255）作为隔离静态 PNG 对照。
        std::vector<std::uint8_t> pixels(8 * 6 * 4, 0);
        for (std::size_t i = 0; i < pixels.size(); i += 4) {
            pixels[i + 2] = 255;
            pixels[i + 3] = 255;
        }
        encoder.SetPixelData(winrt::Windows::Graphics::Imaging::BitmapPixelFormat::Bgra8,
            winrt::Windows::Graphics::Imaging::BitmapAlphaMode::Premultiplied, 8, 6, 96, 96, pixels);
        co_await encoder.FlushAsync();
    }
    std::wstring rustGifPosterPath;
    if (const auto envLen = GetEnvironmentVariableW(L"VPASTE_WINUI_PR1_GIF_POSTER_PATH", nullptr, 0); envLen > 1) {
        rustGifPosterPath.resize(envLen - 1);
        GetEnvironmentVariableW(L"VPASTE_WINUI_PR1_GIF_POSTER_PATH", rustGifPosterPath.data(), envLen);
    }

    auto baseQuery = JsonObject::Parse(LR"({"op":"query","data":{"items":[
        {"hash":"pr1-gif","itemType":"Image","previewText":"RedBlue GIF"},
        {"hash":"pr1-text","itemType":"Text","previewText":"Control text"}]}})");
    sendQuery(baseQuery);
    co_await NextNativeFrame();

    // 3401: 空源 / Loading / Failed 态及空 assetPath Image 回包均保持 imageMatte=Collapsed 并显式转 Failed+Retry。
    stage = 3401;
    {
        auto *gifRow = FindCard(L"pr1-gif");
        winrt::check_hresult(gifRow && gifRow->imageMatte.Visibility() == Visibility::Collapsed &&
            gifRow->contentIcon.Visibility() == Visibility::Visible ? S_OK : E_FAIL);
        RequestCardDetails(L"pr1-gif", true);
        winrt::check_hresult(gifRow->detailState == CardDetailState::Loading &&
            gifRow->imageMatte.Visibility() == Visibility::Collapsed &&
            gifRow->contentIcon.Visibility() == Visibility::Visible ? S_OK : E_FAIL);
        sendCard(L"pr1-gif", gifRow->cardRequestId, JsonObject::Parse(LR"({"mediaError":"Synthetic broken cache"})"));
        winrt::check_hresult(gifRow->detailState == CardDetailState::Failed &&
            gifRow->imageMatte.Visibility() == Visibility::Collapsed &&
            gifRow->contentIcon.Visibility() == Visibility::Visible &&
            gifRow->retryDetails.Visibility() == Visibility::Visible ? S_OK : E_FAIL);

        // 补充防御：Image 行收到匹配 id、空 assetPath 且无 previewLimited/mediaError，必须转 Failed+Retry 而非误置 Ready。
        RequestCardDetails(L"pr1-gif", true);
        sendCard(L"pr1-gif", gifRow->cardRequestId,
            JsonObject::Parse(LR"({"dimensions":"8 × 6","isGif":true,"media":{"width":8,"height":6,"isGif":true,"previewLimited":false}})"));
        winrt::check_hresult(gifRow->detailState == CardDetailState::Failed &&
            gifRow->imageMatte.Visibility() == Visibility::Collapsed &&
            gifRow->contentIcon.Visibility() == Visibility::Visible &&
            gifRow->retryDetails.Visibility() == Visibility::Visible &&
            gifRow->retryDetails.IsEnabled() ? S_OK : E_FAIL);
    }

    // 3402: Limited 占位精准文案/无 Retry；animationLimited 精准断言 Still preview；畸形 rich:{} 触发真行级 try/catch 并可 Retry 恢复。
    stage = 3402;
    {
        RequestCardDetails(L"pr1-gif", true);
        sendCard(L"pr1-gif", FindCard(L"pr1-gif")->cardRequestId,
            JsonObject::Parse(LR"({"dimensions":"4096 × 4096","isGif":true,"media":{"width":4096,"height":4096,"isGif":true,"format":"GIF","sourceBytes":34603008,"previewLimited":true}})"));
        auto *gifRow = FindCard(L"pr1-gif");
        const auto limitedText = std::wstring{gifRow->detailStatus.Text()};
        const auto expectedReduced = std::wstring{Text(L"Reduced preview")};
        winrt::check_hresult(gifRow->detailState == CardDetailState::Limited &&
            gifRow->imageMatte.Visibility() == Visibility::Collapsed &&
            gifRow->contentIcon.Visibility() == Visibility::Visible &&
            gifRow->detailFeedback.Visibility() == Visibility::Visible &&
            limitedText.find(expectedReduced) != std::wstring::npos &&
            gifRow->retryDetails.Visibility() == Visibility::Collapsed &&
            !gifRow->retryDetails.IsEnabled() ? S_OK : E_FAIL);

        RequestCardDetails(L"pr1-gif", true);
        const auto stillReq = FindCard(L"pr1-gif")->cardRequestId;
        auto stillData = JsonObject::Parse(
            LR"({"dimensions":"8 × 6","cardPixelWidth":240,"isGif":true,"media":{"width":8,"height":6,"isGif":true,"format":"GIF","sourceBytes":12582912,"previewLimited":false,"animationLimited":true}})");
        stillData.Insert(L"assetPath", JsonValue::CreateStringValue(pngPath));
        sendCard(L"pr1-gif", stillReq, stillData);
        // 收到有图响应时绝不提前置 Ready，须等 ImageOpened。
        winrt::check_hresult(FindCard(L"pr1-gif")->detailState == CardDetailState::Loading &&
            FindCard(L"pr1-gif")->imageMatte.Visibility() == Visibility::Collapsed ? S_OK : E_FAIL);
        co_await AwaitCardDetailState(L"pr1-gif", stillReq, CardDetailState::Ready);
        const auto stillStatusText = std::wstring{FindCard(L"pr1-gif")->detailStatus.Text()};
        const auto expectedStill = std::wstring{Text(L"Still preview")};
        winrt::check_hresult(FindCard(L"pr1-gif")->imageMatte.Visibility() == Visibility::Visible &&
            FindCard(L"pr1-gif")->detailFeedback.Visibility() == Visibility::Visible &&
            stillStatusText.find(expectedStill) != std::wstring::npos &&
            FindCard(L"pr1-gif")->retryDetails.Visibility() == Visibility::Collapsed ? S_OK : E_FAIL);

        // 注入同时带有效 pngPath（先进入有图加载 Loading 路径而非命中空资产拦截）与缺失 blocks 的畸形 rich:{}，
        // 真正验证 ApplyResponse 行级 try/catch 取消已挂接加载并回滚为 Failed，随后点击 Retry 成功恢复。
        RequestCardDetails(L"pr1-gif", true);
        const auto malformedReq = FindCard(L"pr1-gif")->cardRequestId;
        auto malformedData = JsonObject::Parse(LR"({"cardPixelWidth":240,"rich":{}})");
        malformedData.Insert(L"assetPath", JsonValue::CreateStringValue(pngPath));
        sendCard(L"pr1-gif", malformedReq, malformedData);
        winrt::check_hresult(FindCard(L"pr1-gif")->detailState == CardDetailState::Failed &&
            !FindCard(L"pr1-gif")->pendingBitmap && !FindCard(L"pr1-gif")->bitmapLoadTimer &&
            FindCard(L"pr1-gif")->imageMatte.Visibility() == Visibility::Collapsed &&
            FindCard(L"pr1-gif")->contentIcon.Visibility() == Visibility::Visible &&
            FindCard(L"pr1-gif")->retryDetails.Visibility() == Visibility::Visible &&
            FindCard(L"pr1-gif")->retryDetails.IsEnabled() ? S_OK : E_FAIL);
        const auto beforeRetryInvoke = requests.size();
        Automation::Peers::FrameworkElementAutomationPeer::CreatePeerForElement(FindCard(L"pr1-gif")->retryDetails)
            .GetPattern(Automation::Peers::PatternInterface::Invoke).as<Automation::Provider::IInvokeProvider>().Invoke();
        co_await NextNativeFrame();
        const auto recoveredReq = FindCard(L"pr1-gif")->cardRequestId;
        winrt::check_hresult(recoveredReq != 0 && recoveredReq != malformedReq &&
            hasCardRequestFor(beforeRetryInvoke, L"pr1-gif") ? S_OK : E_FAIL);
        sendCard(L"pr1-gif", recoveredReq, stillData);
        co_await AwaitCardDetailState(L"pr1-gif", recoveredReq, CardDetailState::Ready);
    }

    // 3403: 明确区分 DispatcherQueueTimer 超时与 ImageFailed，断言由真实超时回调递增计数并置 Failed 可重试。
    stage = 3403;
    {
        struct ScopedTimeout {
            std::int64_t previous = g_cardBitmapLoadTimeoutMs;
            explicit ScopedTimeout(std::int64_t ms) noexcept { g_cardBitmapLoadTimeoutMs = ms; }
            ~ScopedTimeout() noexcept { g_cardBitmapLoadTimeoutMs = previous; }
        } shortTimeout{120};
        const auto timeoutBefore = g_cardBitmapTimeoutCount;
        RequestCardDetails(L"pr1-gif", true);
        const auto timeoutReq = FindCard(L"pr1-gif")->cardRequestId;
        AttachCardBitmap(*FindCard(L"pr1-gif"), L"pr1-gif", timeoutReq, pngPath, 240);
        // 清空 UriSource 阻断解码层 ImageOpened/ImageFailed 回调，精确验证由 timer 触发超时回收。
        if (FindCard(L"pr1-gif")->pendingBitmap) FindCard(L"pr1-gif")->pendingBitmap.UriSource(nullptr);
        winrt::check_hresult(FindCard(L"pr1-gif")->detailState == CardDetailState::Loading &&
            FindCard(L"pr1-gif")->bitmapLoadTimer != nullptr &&
            FindCard(L"pr1-gif")->imageMatte.Visibility() == Visibility::Collapsed ? S_OK : E_FAIL);
        co_await AwaitCardDetailState(L"pr1-gif", timeoutReq, CardDetailState::Failed);
        auto &timedOut = *FindCard(L"pr1-gif");
        winrt::check_hresult(g_cardBitmapTimeoutCount == timeoutBefore + 1 &&
            !timedOut.bitmapLoadTimer && !timedOut.pendingBitmap &&
            !timedOut.image.Source() && timedOut.image.Visibility() == Visibility::Collapsed &&
            timedOut.imageMatte.Visibility() == Visibility::Collapsed &&
            timedOut.contentIcon.Visibility() == Visibility::Visible &&
            timedOut.retryDetails.Visibility() == Visibility::Visible &&
            timedOut.retryDetails.IsEnabled() ? S_OK : E_FAIL);
    }

    // 3404: preserveRenderedHistory 与 LIS 复用遇到未就绪/空图非零 cardRequestId 时，分配非零新 id 且明确发出目标 hash 的 card 请求。
    stage = 3404;
    {
        auto &row = *FindCard(L"pr1-gif");
        const auto rowIndex = static_cast<std::size_t>(&row - g_panel.rows.data());
        RequestCardDetails(L"pr1-gif", true);
        const auto stuckReq = row.cardRequestId;
        g_panel.cardRequested[rowIndex] = true;
        const auto beforePreserve = requests.size();
        sendQuery(JsonObject::Parse(baseQuery.Stringify()));
        const auto preserveNewReq = FindCard(L"pr1-gif")->cardRequestId;
        winrt::check_hresult(preserveNewReq != 0 && preserveNewReq != stuckReq &&
            hasCardRequestFor(beforePreserve, L"pr1-gif") ? S_OK : E_FAIL);

        auto &ghost = *FindCard(L"pr1-gif");
        const auto ghostFrame = ghost.frame;
        const auto ghostReq = ghost.cardRequestId;
        ghost.image.Source(nullptr);
        ghost.image.Visibility(Visibility::Collapsed);
        ghost.detailState = CardDetailState::Ready;
        g_panel.cardRequested[rowIndex] = true;
        auto expanded = JsonObject::Parse(baseQuery.Stringify());
        expanded.GetNamedObject(L"data").GetNamedArray(L"items").Append(
            JsonObject::Parse(LR"({"hash":"pr1-extra","itemType":"Text","previewText":"Extra row"})"));
        const auto beforeLis = requests.size();
        sendQuery(expanded);
        const auto lisNewReq = FindCard(L"pr1-gif")->cardRequestId;
        winrt::check_hresult(FindCard(L"pr1-gif")->frame == ghostFrame &&
            lisNewReq != 0 && lisNewReq != ghostReq &&
            hasCardRequestFor(beforeLis, L"pr1-gif") ? S_OK : E_FAIL);
    }

    // 3405: 隔离红/蓝双帧不透明 GIF 经 Rust media_resources 生成的真实静态 PNG 海报加载完成 ImageOpened，
    // 强校验非空 Rust 传入路径、imageMatte 可见性与真实渲染像素非空且含红帧像素。
    stage = 3405;
    {
        winrt::check_hresult(!rustGifPosterPath.empty() ? S_OK : E_FAIL);
        RequestCardDetails(L"pr1-gif", true);
        const auto gifReq = FindCard(L"pr1-gif")->cardRequestId;
        auto gifData = JsonObject::Parse(
            LR"({"dimensions":"4 × 4","cardPixelWidth":240,"isGif":true,"media":{"width":4,"height":4,"isGif":true,"format":"GIF","sourceBytes":120}})");
        gifData.Insert(L"assetPath", JsonValue::CreateStringValue(rustGifPosterPath));
        sendCard(L"pr1-gif", gifReq, gifData);
        winrt::check_hresult(FindCard(L"pr1-gif")->detailState == CardDetailState::Loading &&
            FindCard(L"pr1-gif")->imageMatte.Visibility() == Visibility::Collapsed ? S_OK : E_FAIL);
        co_await AwaitCardDetailState(L"pr1-gif", gifReq, CardDetailState::Ready);
        co_await NextNativeFrame();
        auto &loadedGif = *FindCard(L"pr1-gif");
        const auto decoded = loadedGif.image.Source().try_as<Media::Imaging::BitmapImage>();
        winrt::check_hresult(decoded && decoded.PixelWidth() > 0 && decoded.PixelHeight() > 0 &&
            loadedGif.image.Visibility() == Visibility::Visible && loadedGif.image.Opacity() == 1.0 &&
            loadedGif.imageMatte.Visibility() == Visibility::Visible &&
            loadedGif.contentIcon.Visibility() == Visibility::Collapsed ? S_OK : E_FAIL);
        Media::Imaging::RenderTargetBitmap rendered;
        co_await rendered.RenderAsync(loadedGif.image);
        const auto buffer = co_await rendered.GetPixelsAsync();
        winrt::com_array<std::uint8_t> pixels(buffer.Length());
        winrt::Windows::Storage::Streams::DataReader::FromBuffer(buffer).ReadBytes(pixels);
        unsigned redOpaquePixels = 0;
        for (std::size_t i = 0; i + 3 < pixels.size(); i += 4) {
            // RenderTargetBitmap 输出 BGRA8：纯红首帧对应 R >= 200, G <= 40, B <= 40, A >= 200。
            if (pixels[i + 2] >= 200 && pixels[i + 1] <= 40 && pixels[i] <= 40 && pixels[i + 3] >= 200) {
                ++redOpaquePixels;
            }
        }
        std::fprintf(stderr, "WinUI PR-1 Rust GIF poster render: %dx%d redOpaquePixels=%u\n",
            decoded.PixelWidth(), decoded.PixelHeight(), redOpaquePixels);
        winrt::check_hresult(redOpaquePixels > 0 ? S_OK : E_FAIL);
    }

    // 3406: 挂起 Loading（尚无 bitmap/timer）期间隐藏/回收作废旧 id，迟到带图回包被丢弃，重显后自动发出新 card 补查。
    stage = 3406;
    {
        auto *gifRow = FindCard(L"pr1-gif");
        const auto gifIdx = static_cast<std::size_t>(gifRow - g_panel.rows.data());
        ClearCardImageVisual(*gifRow, true);
        RequestCardDetails(L"pr1-gif", true);
        const auto pendingHideReq = gifRow->cardRequestId;
        winrt::check_hresult(pendingHideReq != 0 && gifRow->detailState == CardDetailState::Loading &&
            !gifRow->pendingBitmap && !gifRow->bitmapLoadTimer ? S_OK : E_FAIL);

        SetVisible(false, false, false);
        co_await NextNativeFrame();
        winrt::check_hresult(gifRow->cardRequestId == 0 && !g_panel.cardRequested[gifIdx] &&
            gifRow->detailState == CardDetailState::Idle ? S_OK : E_FAIL);
        // 注入迟到旧 id 的带图回包，必须被直接丢弃不得挂图启表。
        auto latePayload = JsonObject::Parse(LR"({"dimensions":"8 × 6","cardPixelWidth":240,"media":{"width":8,"height":6,"format":"PNG"}})");
        latePayload.Insert(L"assetPath", JsonValue::CreateStringValue(pngPath));
        sendCard(L"pr1-gif", pendingHideReq, latePayload);
        winrt::check_hresult(!gifRow->pendingBitmap && !gifRow->bitmapLoadTimer &&
            !gifRow->image.Source() && gifRow->cardRequestId == 0 ? S_OK : E_FAIL);

        const auto beforeReshow = requests.size();
        SetVisible(true, false, false);
        co_await NextNativeFrame();
        const auto reshowReq = FindCard(L"pr1-gif")->cardRequestId;
        winrt::check_hresult(reshowReq != 0 && reshowReq != pendingHideReq &&
            hasCardRequestFor(beforeReshow, L"pr1-gif") ? S_OK : E_FAIL);

        // 模拟容器回收（InRecycleQueue）作废挂起 Loading 请求，迟到旧回包同样被丢弃。
        const auto recycleReq = FindCard(L"pr1-gif")->cardRequestId;
        ResetIncompleteBitmapLoadAt(gifIdx);
        winrt::check_hresult(FindCard(L"pr1-gif")->cardRequestId == 0 && !g_panel.cardRequested[gifIdx] ? S_OK : E_FAIL);
        sendCard(L"pr1-gif", recycleReq, latePayload);
        winrt::check_hresult(!FindCard(L"pr1-gif")->pendingBitmap && !FindCard(L"pr1-gif")->bitmapLoadTimer &&
            !FindCard(L"pr1-gif")->image.Source() ? S_OK : E_FAIL);
    }

    // 3407: pending 挂图期间触发 RemoveHistoryRow 删卡提前取消 timer/订阅，后续迟到事件不崩不复活。
    stage = 3407;
    {
        auto delQuery = JsonObject::Parse(LR"({"op":"query","data":{"items":[
            {"hash":"pr1-delete-me","itemType":"Image","previewText":"To delete"},
            {"hash":"pr1-survivor","itemType":"Text","previewText":"Survivor"}]}})");
        sendQuery(delQuery);
        co_await NextNativeFrame();
        auto *victim = FindCard(L"pr1-delete-me");
        winrt::check_hresult(victim != nullptr ? S_OK : E_FAIL);
        struct ScopedTimeout {
            std::int64_t previous = g_cardBitmapLoadTimeoutMs;
            explicit ScopedTimeout(std::int64_t ms) noexcept { g_cardBitmapLoadTimeoutMs = ms; }
            ~ScopedTimeout() noexcept { g_cardBitmapLoadTimeoutMs = previous; }
        } shortTimeout{80};
        const auto timeoutBeforeDelete = g_cardBitmapTimeoutCount;
        RequestCardDetails(L"pr1-delete-me", true);
        const auto deleteReq = victim->cardRequestId;
        AttachCardBitmap(*victim, L"pr1-delete-me", deleteReq, pngPath, 240);
        const auto savedTimer = victim->bitmapLoadTimer;
        const auto savedBitmap = victim->pendingBitmap;
        if (savedBitmap) savedBitmap.UriSource(nullptr);
        winrt::check_hresult(savedTimer != nullptr && savedTimer.IsRunning() && savedBitmap != nullptr ? S_OK : E_FAIL);

        RemoveHistoryRow(0);
        winrt::check_hresult(!savedTimer.IsRunning() && !FindCard(L"pr1-delete-me") && FindCard(L"pr1-survivor") != nullptr ? S_OK : E_FAIL);
        // 迟到的完成/超时回调到达必须静默忽略，且已停止的计时器绝不会在等待后触发计数增长。
        CompleteCardBitmap(L"pr1-delete-me", deleteReq, savedBitmap, true);
        HandleCardBitmapTimeout(L"pr1-delete-me", deleteReq, savedBitmap);
        for (int frame = 0; frame < 15; ++frame) co_await NextNativeFrame();
        winrt::check_hresult(!FindCard(L"pr1-delete-me") && g_cardBitmapTimeoutCount == timeoutBeforeDelete ? S_OK : E_FAIL);
    }

    // 3408: PR-2 契约回归：验证 previewTier Level 1 静态提示、Level 2 含 13 字节头宽高与降级原因的完整占位（零 Retry），
    // 以及 WinUiQueueView 严格只消费后端静态 thumbnailPath，绝不回退直读 content/previewContent 原图。
    stage = 3408;
    {
        auto pr2Query = JsonObject::Parse(LR"({"op":"query","data":{"items":[
            {"hash":"pr2-level1","itemType":"Image","previewText":""},
            {"hash":"pr2-level2","itemType":"Image","previewText":""},
            {"hash":"pr2-missing","itemType":"Image","previewText":""}]}})");
        sendQuery(pr2Query);
        co_await NextNativeFrame();

        // Level 1 (staticPosterOnly)：加载静态首帧并显示 Still preview，无 Retry。
        RequestCardDetails(L"pr2-level1", true);
        const auto level1Req = FindCard(L"pr2-level1")->cardRequestId;
        auto level1Data = JsonObject::Parse(
            LR"({"dimensions":"1920 × 1080","cardPixelWidth":240,"isGif":true,"media":{"schemaVersion":2,"width":1920,"height":1080,"isGif":true,"frameCount":201,"allFramesVerified":false,"previewTier":"staticPosterOnly","degradeReason":"tooManyFrames","format":"GIF","sourceBytes":8388608,"previewLimited":false,"animationLimited":true}})");
        level1Data.Insert(L"assetPath", JsonValue::CreateStringValue(pngPath));
        sendCard(L"pr2-level1", level1Req, level1Data);
        co_await AwaitCardDetailState(L"pr2-level1", level1Req, CardDetailState::Ready);
        {
            auto *row = FindCard(L"pr2-level1");
            const auto noteText = std::wstring{row->detailStatus.Text()};
            const auto expectedStill = std::wstring{Text(L"Still preview")};
            winrt::check_hresult(row->imageMatte.Visibility() == Visibility::Visible &&
                row->detailFeedback.Visibility() == Visibility::Visible &&
                noteText.find(expectedStill) != std::wstring::npos &&
                row->retryDetails.Visibility() == Visibility::Collapsed ? S_OK : E_FAIL);
        }

        // Level 2 (metadataPlaceholderOnly)：展示 13 字节头读出的宽高、GIF、体积与降级原因，无路径/哈希泄漏且禁 Retry。
        RequestCardDetails(L"pr2-level2", true);
        const auto level2Req = FindCard(L"pr2-level2")->cardRequestId;
        auto level2Data = JsonObject::Parse(
            LR"({"dimensions":"1920 × 1080","cardPixelWidth":240,"isGif":false,"media":{"schemaVersion":2,"width":1920,"height":1080,"isGif":false,"frameCount":0,"allFramesVerified":false,"previewTier":"metadataPlaceholderOnly","degradeReason":"fileTooLarge","format":"GIF","sourceBytes":34603008,"previewLimited":true,"animationLimited":true}})");
        sendCard(L"pr2-level2", level2Req, level2Data);
        {
            auto *row = FindCard(L"pr2-level2");
            const auto statusText = std::wstring{row->detailStatus.Text()};
            const auto expectedReason = std::wstring{Text(L"File too large")};
            winrt::check_hresult(row->detailState == CardDetailState::Limited &&
                row->preview.Text() == Text(L"Image") &&
                row->imageMatte.Visibility() == Visibility::Collapsed &&
                row->contentIcon.Visibility() == Visibility::Visible &&
                row->detailFeedback.Visibility() == Visibility::Visible &&
                statusText.find(L"1920 × 1080") != std::wstring::npos &&
                statusText.find(L"GIF") != std::wstring::npos &&
                statusText.find(expectedReason) != std::wstring::npos &&
                row->retryDetails.Visibility() == Visibility::Collapsed &&
                !row->retryDetails.IsEnabled() ? S_OK : E_FAIL);
        }

        // Level 2 (sourceMissing)：缺失源文件统一进不可重试 L2 占位，明确展示 Source file missing 且禁 Retry。
        RequestCardDetails(L"pr2-missing", true);
        const auto missingReq = FindCard(L"pr2-missing")->cardRequestId;
        auto missingData = JsonObject::Parse(
            LR"({"dimensions":"","cardPixelWidth":240,"isGif":false,"media":{"schemaVersion":2,"width":0,"height":0,"isGif":false,"frameCount":0,"allFramesVerified":false,"previewTier":"metadataPlaceholderOnly","degradeReason":"sourceMissing","format":"GIF","sourceBytes":0,"previewLimited":true,"animationLimited":true}})");
        sendCard(L"pr2-missing", missingReq, missingData);
        {
            auto *row = FindCard(L"pr2-missing");
            const auto statusText = std::wstring{row->detailStatus.Text()};
            const auto expectedMissing = std::wstring{Text(L"Source file missing")};
            winrt::check_hresult(row->detailState == CardDetailState::Limited &&
                row->imageMatte.Visibility() == Visibility::Collapsed &&
                row->contentIcon.Visibility() == Visibility::Visible &&
                row->detailFeedback.Visibility() == Visibility::Visible &&
                statusText.find(expectedMissing) != std::wstring::npos &&
                row->retryDetails.Visibility() == Visibility::Collapsed &&
                !row->retryDetails.IsEnabled() ? S_OK : E_FAIL);
        }

        // WinUiQueueView 队列缩略图隔离：无 thumbnailPath 时即使给了 content/previewContent 原图也不挂 Image；
        // 提供受控静态 PNG thumbnailPath 时才挂载 Image。
        if (g_panel.queueView) {
            auto queueState = JsonObject::Parse(LR"({"revision":9901,"busy":false,"capacity":100,"undoHash":null})");
            JsonArray queueItems;
            auto rawOnly = JsonObject::Parse(LR"({"hash":"q-raw-only","itemType":"Image","appSource":"Test"})");
            rawOnly.Insert(L"content", JsonValue::CreateStringValue(pngPath));
            rawOnly.Insert(L"previewContent", JsonValue::CreateStringValue(pngPath));
            rawOnly.Insert(L"thumbnailPath", JsonValue::CreateStringValue(L""));
            queueItems.Append(rawOnly);

            auto thumbReady = JsonObject::Parse(LR"({"hash":"q-thumb-ready","itemType":"Image","appSource":"Test"})");
            thumbReady.Insert(L"content", JsonValue::CreateStringValue(L"Z:\\never-load-original.gif"));
            thumbReady.Insert(L"previewContent", JsonValue::CreateStringValue(L"Z:\\never-load-preview.gif"));
            thumbReady.Insert(L"thumbnailPath", JsonValue::CreateStringValue(pngPath));
            queueItems.Append(thumbReady);
            queueState.Insert(L"items", queueItems);

            g_panel.queueView->SetState(queueState);
            co_await NextNativeFrame();
            const auto queueRoot = g_panel.queueView->Root().as<Grid>();
            const auto queueRows = queueRoot.Children().GetAt(1).as<ScrollViewer>().Content().as<StackPanel>();
            winrt::check_hresult(queueRows.Children().Size() == 2 ? S_OK : E_FAIL);
            const auto rowIdentityChildren = [&](std::uint32_t idx) {
                return queueRows.Children().GetAt(idx).as<Border>().Child().as<Grid>()
                    .Children().GetAt(0).as<Button>().Content().as<Grid>()
                    .Children().GetAt(0).as<Grid>().Children();
            };
            // 第 0 行无 thumbnailPath：绝不回退加载 content/previewContent，只保留类型图标 1 个子节点。
            winrt::check_hresult(rowIdentityChildren(0).Size() == 1 ? S_OK : E_FAIL);
            // 第 1 行有静态 thumbnailPath：挂载 Image 子节点（类型图标 + Image = 2）。
            winrt::check_hresult(rowIdentityChildren(1).Size() == 2 &&
                rowIdentityChildren(1).GetAt(1).try_as<Image>() != nullptr ? S_OK : E_FAIL);
        }
    }

    // 3408: Phase 3 / PR-3 全面真实事件驱动自测（红线 02/04/05/06/08）：
    // 覆盖精确 139/140ms 防抖、真实面板显隐/滚动/菜单/队列多选/阅读器/共享预览窗/WM_SETTINGCHANGE 减弱动画、
    // 鼠键彻底隔离（键选 A -> 抖动不抢焦 -> 悬停 B -> 移出回落 A）、全程 2500ms 超时（丢包 & 读盘超时 + 同目标可重试）、
    // 同路径换源刷新海报像素（红 A -> 201 帧 L1 绿 B）与篡改副本 CNG SHA-256 校验失败拒播。
    stage = 3408;
    {
        const winrt::apartment_context ui;
        struct ScopedGifTestFlags {
            bool prevAllowInactive;
            bool prevForceReduced;
            bool prevWindowActive;
            std::int64_t prevTimeoutMs;
            std::int64_t prevReadDelayMs;
            ScopedGifTestFlags() noexcept
                : prevAllowInactive(g_allowInactiveForegroundForGifTest),
                  prevForceReduced(g_forceReducedMotionForGifTest),
                  prevWindowActive(g_activeGif.windowActive),
                  prevTimeoutMs(g_gifLoadTimeoutMs),
                  prevReadDelayMs(g_testGifBackgroundReadDelayMs) {
                g_allowInactiveForegroundForGifTest = true;
                g_forceReducedMotionForGifTest = false;
                g_activeGif.windowActive = true;
                g_testGifBackgroundReadDelayMs = 0;
            }
            ~ScopedGifTestFlags() noexcept {
                StopActiveGif(true);
                g_activeGif.historyScrolling = false;
                g_activeGif.menuOpenDepth = 0;
                g_activeGif.readerOpen = false;
                g_activeGif.sharedPreviewOpen = false;
                g_activeGif.pointerHash.clear();
                g_activeGif.keyboardSelectedHash.clear();
                g_activeGif.lastPointerPoint.reset();
                g_activeGif.keyboardSuppressesPointer = false;
                g_allowInactiveForegroundForGifTest = prevAllowInactive;
                g_forceReducedMotionForGifTest = prevForceReduced;
                g_activeGif.windowActive = prevWindowActive;
                g_gifLoadTimeoutMs = prevTimeoutMs;
                g_testGifBackgroundReadDelayMs = prevReadDelayMs;
            }
        } gifTestGuard;

        // 在隔离临时目录写入精确 1x1 双帧 GIF89a 及纯红/纯绿两张 16x16 PNG 夹具，计算真实 CNG SHA-256 摘要。
        wchar_t tempDirBuf[MAX_PATH]{};
        winrt::check_bool(GetTempPathW(MAX_PATH, tempDirBuf) > 0);
        const std::wstring animGifPath = std::wstring(tempDirBuf) + L"vpaste-pr3-self-test-anim.gif";
        const std::wstring redPosterPath = std::wstring(tempDirBuf) + L"vpaste-pr3-self-test-red.png";
        const std::wstring greenPosterPath = std::wstring(tempDirBuf) + L"vpaste-pr3-self-test-green.png";
        std::wstring animGifSha256;
        {
            static constexpr std::uint8_t kMinimalTwoFrameGif[] = {
                'G','I','F','8','9','a',
                0x01,0x00, 0x01,0x00, 0x80,0x00,0x00,
                0xFF,0x00,0x00, 0x00,0x00,0xFF,
                // NETSCAPE2.0 loop=0
                0x21,0xFF,0x0B,'N','E','T','S','C','A','P','E','2','.','0',0x03,0x01,0x00,0x00,0x00,
                // Frame 0 (120ms, index=0 red: Clear=4, 0, EOI=5 => 0x44, 0x01)
                0x21,0xF9,0x04,0x08,0x0C,0x00,0x00,0x00,
                0x2C,0x00,0x00,0x00,0x00,0x01,0x00,0x01,0x00,0x00,
                0x02,0x02,0x44,0x01,0x00,
                // Frame 1 (120ms, index=1 blue: Clear=4, 1, EOI=5 => 0x4C, 0x01)
                0x21,0xF9,0x04,0x08,0x0C,0x00,0x00,0x00,
                0x2C,0x00,0x00,0x00,0x00,0x01,0x00,0x01,0x00,0x00,
                0x02,0x02,0x4C,0x01,0x00,
                0x3B
            };
            std::vector<std::uint8_t> gifVec(std::begin(kMinimalTwoFrameGif), std::end(kMinimalTwoFrameGif));
            animGifSha256 = ComputeSha256Hex(gifVec);
            winrt::check_hresult(animGifSha256.size() == 64 ? S_OK : E_FAIL);
            HANDLE f = CreateFileW(animGifPath.c_str(), GENERIC_WRITE, 0, nullptr, CREATE_ALWAYS, FILE_ATTRIBUTE_NORMAL, nullptr);
            winrt::check_bool(f != INVALID_HANDLE_VALUE);
            DWORD written = 0;
            const BOOL ok = WriteFile(f, kMinimalTwoFrameGif, sizeof(kMinimalTwoFrameGif), &written, nullptr);
            CloseHandle(f);
            winrt::check_bool(ok && written == sizeof(kMinimalTwoFrameGif));
        }
        // 用 WIC/Windows.Graphics.Imaging 生成纯红与纯绿 16x16 PNG，用于真像素级验证同路径换源刷新。
        const auto writeSolidPng = [&](std::wstring const &path, std::uint8_t r, std::uint8_t g, std::uint8_t b)
            -> winrt::Windows::Foundation::IAsyncAction {
            using namespace winrt::Windows::Graphics::Imaging;
            using namespace winrt::Windows::Storage::Streams;
            InMemoryRandomAccessStream memStream;
            auto encoder = co_await BitmapEncoder::CreateAsync(BitmapEncoder::PngEncoderId(), memStream);
            std::vector<std::uint8_t> rgba(16u * 16u * 4u);
            for (std::size_t i = 0; i < 16u * 16u; ++i) {
                rgba[i * 4 + 0] = r;
                rgba[i * 4 + 1] = g;
                rgba[i * 4 + 2] = b;
                rgba[i * 4 + 3] = 255;
            }
            encoder.SetPixelData(BitmapPixelFormat::Rgba8, BitmapAlphaMode::Straight, 16, 16, 96.0, 96.0, rgba);
            co_await encoder.FlushAsync();
            const auto size = static_cast<std::uint32_t>(memStream.Size());
            std::vector<std::uint8_t> pngBytes(size);
            DataReader reader{memStream.GetInputStreamAt(0)};
            co_await reader.LoadAsync(size);
            reader.ReadBytes(pngBytes);
            reader.Close();
            memStream.Close();
            HANDLE f = CreateFileW(path.c_str(), GENERIC_WRITE, 0, nullptr, CREATE_ALWAYS, FILE_ATTRIBUTE_NORMAL, nullptr);
            winrt::check_bool(f != INVALID_HANDLE_VALUE);
            DWORD written = 0;
            const BOOL ok = WriteFile(f, pngBytes.data(), static_cast<DWORD>(pngBytes.size()), &written, nullptr);
            CloseHandle(f);
            winrt::check_bool(ok && written == pngBytes.size());
        };
        co_await writeSolidPng(redPosterPath, 255, 0, 0);
        co_await writeSolidPng(greenPosterPath, 0, 220, 0);

        struct DeleteTempGifGuard {
            std::vector<std::wstring> paths;
            ~DeleteTempGifGuard() noexcept {
                for (auto const &p : paths) DeleteFileW(p.c_str());
            }
        } tempGifCleanup{{animGifPath, redPosterPath, greenPosterPath}};

        // 确保面板可见且装入 3 张 Level 0 GIF 卡 + 1 张 Level 1 静态预览 GIF 卡 + 多张填充卡支持真实滚动滚出视口。
        SetVisible(true, true, false);
        co_await AwaitDockRevealForTest();
        co_await NextNativeFrame();

        auto pr3Query = JsonObject::Parse(
            LR"({"op":"query","data":{"items":[
                {"hash":"pr3-gif-a","itemType":"Image","previewText":"GIF A","tags":[]},
                {"hash":"pr3-gif-b","itemType":"Image","previewText":"GIF B","tags":[]},
                {"hash":"pr3-gif-c","itemType":"Image","previewText":"GIF C","tags":[]},
                {"hash":"pr3-gif-l1","itemType":"Image","previewText":"GIF L1","tags":[]},
                {"hash":"pr3-pad-1","itemType":"Text","previewText":"Pad 1","tags":[]},
                {"hash":"pr3-pad-2","itemType":"Text","previewText":"Pad 2","tags":[]},
                {"hash":"pr3-pad-3","itemType":"Text","previewText":"Pad 3","tags":[]},
                {"hash":"pr3-pad-4","itemType":"Text","previewText":"Pad 4","tags":[]},
                {"hash":"pr3-pad-5","itemType":"Text","previewText":"Pad 5","tags":[]},
                {"hash":"pr3-pad-6","itemType":"Text","previewText":"Pad 6","tags":[]}
            ],"hasMore":false}})");
        sendQuery(pr3Query);
        co_await NextNativeFrame();

        const auto loadStaticGifCard = [&](std::wstring const &hash, wchar_t const *tier, std::wstring const &asset)
            -> winrt::Windows::Foundation::IAsyncAction {
            RequestCardDetails(hash, true);
            const auto reqId = FindCard(hash)->cardRequestId;
            auto cardData = JsonObject::Parse(
                LR"({"dimensions":"16 × 16","cardPixelWidth":240,"isGif":true,"media":{"schemaVersion":2,"width":16,"height":16,"isGif":true,"isAnimatedGif":true,"frameCount":2,"allFramesVerified":true,"format":"GIF","sourceBytes":120,"previewLimited":false,"animationLimited":false}})");
            cardData.GetNamedObject(L"media").Insert(L"previewTier", JsonValue::CreateStringValue(tier));
            cardData.Insert(L"assetPath", JsonValue::CreateStringValue(asset));
            sendCard(hash.c_str(), reqId, cardData);
            co_await AwaitCardDetailState(hash, reqId, CardDetailState::Ready);
        };
        co_await loadStaticGifCard(L"pr3-gif-a", L"autoPlayOnFocus", redPosterPath);
        co_await loadStaticGifCard(L"pr3-gif-b", L"autoPlayOnFocus", pngPath);
        co_await loadStaticGifCard(L"pr3-gif-c", L"autoPlayOnFocus", pngPath);
        co_await loadStaticGifCard(L"pr3-gif-l1", L"staticPosterOnly", pngPath);
        co_await NextNativeFrame();

        const auto findLastAnimatedReq = [&](std::size_t fromIdx, std::wstring const &hash) -> std::uint64_t {
            for (std::size_t i = requests.size(); i > fromIdx; --i) {
                const auto parsed = JsonObject::Parse(winrt::to_hstring(requests[i - 1]));
                if (parsed.GetNamedString(L"op", L"") == L"cardAnimated" &&
                    parsed.GetNamedString(L"hash", L"") == hash) {
                    return static_cast<std::uint64_t>(parsed.GetNamedNumber(L"id", 0));
                }
            }
            return 0;
        };

        const auto sendCardAnimated = [&](std::wstring const &hash, std::uint64_t reqId,
                                          std::wstring const &path, std::wstring const &sha256,
                                          std::wstring const &assetPath = {},
                                          wchar_t const *previewTier = L"autoPlayOnFocus",
                                          wchar_t const *degradeReason = L"none",
                                          bool animationLimited = false,
                                          bool previewLimited = false) {
            JsonObject envelope;
            envelope.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(reqId)));
            envelope.Insert(L"op", JsonValue::CreateStringValue(L"cardAnimated"));
            auto data = JsonObject::Parse(
                LR"({"dimensions":"16 × 16","cardPixelWidth":240,"isGif":true,"media":{"schemaVersion":2,"width":16,"height":16,"isGif":true,"isAnimatedGif":true,"frameCount":2,"allFramesVerified":true,"format":"GIF","sourceBytes":120}})");
            auto mediaObj = data.GetNamedObject(L"media");
            mediaObj.Insert(L"previewTier", JsonValue::CreateStringValue(previewTier));
            mediaObj.Insert(L"degradeReason", JsonValue::CreateStringValue(degradeReason));
            mediaObj.Insert(L"animationLimited", JsonValue::CreateBooleanValue(animationLimited));
            mediaObj.Insert(L"previewLimited", JsonValue::CreateBooleanValue(previewLimited));
            data.Insert(L"hash", JsonValue::CreateStringValue(hash));
            data.Insert(L"animationPath", JsonValue::CreateStringValue(path));
            data.Insert(L"animationSha256", JsonValue::CreateStringValue(sha256));
            data.Insert(L"assetPath", JsonValue::CreateStringValue(assetPath));
            envelope.Insert(L"data", data);
            ApplyResponse(winrt::to_string(envelope.Stringify()));
        };

        const auto awaitPlaying = [&](std::wstring const &hash) -> winrt::Windows::Foundation::IAsyncAction {
            const winrt::apartment_context ui;
            const auto deadline = std::chrono::steady_clock::now() + std::chrono::seconds(3);
            while (std::chrono::steady_clock::now() < deadline) {
                if (g_activeGif.phase == ActiveGifPhase::Playing && g_activeGif.targetHash == hash) {
                    co_return;
                }
                co_await winrt::resume_after(std::chrono::milliseconds(16));
                co_await ui;
            }
            winrt::check_hresult(HRESULT_FROM_WIN32(ERROR_TIMEOUT));
        };

        const auto countVisibleAnimatedRows = [&]() -> int {
            int count = 0;
            for (auto const &r : g_panel.rows) {
                if (r.animatedImage && (r.animatedImage.Visibility() == Visibility::Visible || r.animatedImage.Source() != nullptr)) {
                    ++count;
                }
            }
            return count;
        };

        const auto assertStoppedCleanly = [&](std::wstring const &hash) {
            auto *r = FindCard(hash);
            winrt::check_hresult(g_activeGif.phase == ActiveGifPhase::Idle &&
                countVisibleAnimatedRows() == 0 &&
                r && r->animatedImage.Visibility() == Visibility::Collapsed &&
                r->animatedImage.Source() == nullptr &&
                r->image.Visibility() == Visibility::Visible ? S_OK : E_FAIL);
        };

        const auto driveToPlaying = [&](std::wstring const &hash) -> winrt::Windows::Foundation::IAsyncAction {
            const winrt::apartment_context ui;
            const auto mark = requests.size();
            SyncActiveGifPlayback();
            const auto deadline = std::chrono::steady_clock::now() + std::chrono::milliseconds(800);
            std::uint64_t reqId = 0;
            while (std::chrono::steady_clock::now() < deadline) {
                reqId = findLastAnimatedReq(mark, hash);
                if (reqId != 0) break;
                co_await winrt::resume_after(std::chrono::milliseconds(16));
                co_await ui;
            }
            winrt::check_hresult(reqId != 0 ? S_OK : E_FAIL);
            const auto *row = FindCard(hash);
            sendCardAnimated(hash, reqId, animGifPath, animGifSha256, row ? row->committedAssetPath : L"");
            co_await awaitPlaying(hash);
        };

        const auto sampleRedGreenPixels = [&](winrt::Microsoft::UI::Xaml::FrameworkElement element,
                                              std::shared_ptr<std::pair<std::uint32_t, std::uint32_t>> outCounts)
            -> winrt::Windows::Foundation::IAsyncAction {
            using namespace winrt::Microsoft::UI::Xaml::Media::Imaging;
            using namespace winrt::Windows::Storage::Streams;
            element.UpdateLayout();
            RenderTargetBitmap rtb;
            co_await rtb.RenderAsync(element);
            const auto buffer = co_await rtb.GetPixelsAsync();
            std::vector<std::uint8_t> bytes(buffer.Length());
            DataReader::FromBuffer(buffer).ReadBytes(bytes);
            std::uint32_t redCount = 0, greenCount = 0;
            for (std::size_t i = 0; i + 3 < bytes.size(); i += 4) {
                const std::uint8_t b = bytes[i + 0];
                const std::uint8_t g = bytes[i + 1];
                const std::uint8_t r = bytes[i + 2];
                if (r >= 200 && g <= 60 && b <= 60) ++redCount;
                if (g >= 180 && r <= 60 && b <= 60) ++greenCount;
            }
            *outCounts = {redCount, greenCount};
        };

        // 1. 精确 139ms / 140ms 防抖纯边界校验 + 非焦点卡片仅显静态海报。
        winrt::check_hresult(!ShouldTriggerGifDebounce(139, 140) &&
            ShouldTriggerGifDebounce(140, 140) ? S_OK : E_FAIL);

        StopActiveGif(false);
        g_selectedHash.clear();
        g_activeGif.keyboardSelectedHash.clear();
        SyncActiveGifPlayback();
        for (auto const &h : {L"pr3-gif-a", L"pr3-gif-b", L"pr3-gif-c", L"pr3-gif-l1"}) {
            auto *r = FindCard(h);
            winrt::check_hresult(r->image.Visibility() == Visibility::Visible &&
                r->animatedImage.Visibility() == Visibility::Collapsed &&
                r->animatedImage.Source() == nullptr ? S_OK : E_FAIL);
        }

        // 2. 切焦点到 pr3-gif-a：无静默跳过，拦截回调记录真实发出时刻并必断言 < 135ms 严格未发、实发耗时 >= 140ms。
        const auto reqMark1 = requests.size();
        const auto focusStart = std::chrono::steady_clock::now();
        g_panel.history.SelectedIndex(0);
        UpdateSingleHistorySelection(0);
        NotifyGifKeyboardNavigation();
        co_await winrt::resume_after(std::chrono::milliseconds(70));
        co_await ui;
        const auto elapsedBeforeBoundary = std::chrono::duration_cast<std::chrono::milliseconds>(
            std::chrono::steady_clock::now() - focusStart).count();
        winrt::check_hresult(elapsedBeforeBoundary < 135 &&
            findLastAnimatedReq(reqMark1, L"pr3-gif-a") == 0 ? S_OK : E_FAIL);
        std::uint64_t animReqA = 0;
        long long actualSendMs = 0;
        for (int attempt = 0; attempt < 25; ++attempt) {
            co_await winrt::resume_after(std::chrono::milliseconds(15));
            co_await ui;
            for (std::size_t i = requests.size(); i > reqMark1; --i) {
                const auto parsed = JsonObject::Parse(winrt::to_hstring(requests[i - 1]));
                if (parsed.GetNamedString(L"op", L"") == L"cardAnimated" &&
                    parsed.GetNamedString(L"hash", L"") == L"pr3-gif-a") {
                    animReqA = static_cast<std::uint64_t>(parsed.GetNamedNumber(L"id", 0));
                    actualSendMs = std::chrono::duration_cast<std::chrono::milliseconds>(
                        g_testRequestTimes[i - 1] - focusStart).count();
                    break;
                }
            }
            if (animReqA != 0) break;
        }
        winrt::check_hresult(animReqA != 0 && actualSendMs >= 140 ? S_OK : E_FAIL);
        sendCardAnimated(L"pr3-gif-a", animReqA, animGifPath, animGifSha256, redPosterPath);
        co_await awaitPlaying(L"pr3-gif-a");
        {
            auto *rowA = FindCard(L"pr3-gif-a");
            winrt::check_hresult(countVisibleAnimatedRows() == 1 &&
                rowA->animatedImage.Visibility() == Visibility::Visible &&
                rowA->animatedImage.Source() != nullptr &&
                rowA->image.Visibility() == Visibility::Collapsed &&
                g_activeGif.activeBitmap && g_activeGif.activeBitmap.IsAnimatedBitmap() &&
                g_activeGif.activeBitmap.IsPlaying() ? S_OK : E_FAIL);
        }

        // 3. 鼠键彻底隔离（红线 05）：当前键选 A 且处于指针静止抑制态；
        //    静止重挂首次点 & < 2 DIP 微抖绝不抢焦或覆盖键选；真实移动 >= 2 DIP 悬停 B 切权但保留键选 A；
        //    移出 B 后准确回落到键选 A。
        stage = 34083;
        HoverHistoryCard(L"pr3-gif-b", L"Image", {100.0f, 50.0f}, false, false);
        HoverHistoryCard(L"pr3-gif-b", L"Image", {101.0f, 50.0f}, false, false);
        winrt::check_hresult(g_selectedHash == L"pr3-gif-a" &&
            g_activeGif.keyboardSelectedHash == L"pr3-gif-a" &&
            g_activeGif.phase == ActiveGifPhase::Playing &&
            g_activeGif.targetHash == L"pr3-gif-a" ? S_OK : E_FAIL);

        const auto reqMarkHoverB = requests.size();
        HoverHistoryCard(L"pr3-gif-b", L"Image", {112.0f, 50.0f}, false, false);
        winrt::check_hresult(g_activeGif.pointerHash == L"pr3-gif-b" &&
            g_activeGif.keyboardSelectedHash == L"pr3-gif-a" &&
            FindCard(L"pr3-gif-a")->animatedImage.Visibility() == Visibility::Collapsed &&
            FindCard(L"pr3-gif-a")->image.Visibility() == Visibility::Visible ? S_OK : E_FAIL);
        co_await winrt::resume_after(std::chrono::milliseconds(190));
        co_await ui;
        const auto animReqB = findLastAnimatedReq(reqMarkHoverB, L"pr3-gif-b");
        winrt::check_hresult(animReqB != 0 ? S_OK : E_FAIL);
        sendCardAnimated(L"pr3-gif-b", animReqB, animGifPath, animGifSha256, pngPath);
        co_await awaitPlaying(L"pr3-gif-b");

        // 指针离开卡片 B：必须 0ms 停播 B，且控件 SelectedIndex、逻辑选择与独立键选三者全部同步回落到 A。
        NotifyGifPointerExited(L"pr3-gif-b");
        winrt::check_hresult(g_panel.history.SelectedIndex() == 0 &&
            g_selectedHash == L"pr3-gif-a" &&
            g_activeGif.keyboardSelectedHash == L"pr3-gif-a" &&
            g_activeGif.pointerHash.empty() &&
            g_activeGif.targetHash == L"pr3-gif-a" &&
            FindCard(L"pr3-gif-b")->animatedImage.Visibility() == Visibility::Collapsed &&
            FindCard(L"pr3-gif-b")->image.Visibility() == Visibility::Visible ? S_OK : E_FAIL);

        // 真实按右箭头推进（严禁手调同步绕过）：必须从 A 准确推进到相邻 B，控件索引/逻辑选择/播放目标全程一致。
        const auto reqMarkRapid = requests.size();
        winrt::check_bool(HandlePreviewKey(winrt::Windows::System::VirtualKey::Right, false, false, false, false));
        co_await NextNativeFrame();
        winrt::check_hresult(g_panel.history.SelectedIndex() == 1 &&
            g_selectedHash == L"pr3-gif-b" &&
            g_activeGif.keyboardSelectedHash == L"pr3-gif-b" &&
            g_activeGif.targetHash == L"pr3-gif-b" ? S_OK : E_FAIL);

        // 4. 快速连切 3 张 GIF（A -> 右箭头 B -> 20ms 后右箭头 C）：最终仅最后 1 张 C 播放（单活跃 = 1）。
        stage = 34084;
        co_await winrt::resume_after(std::chrono::milliseconds(20));
        co_await ui;
        winrt::check_bool(HandlePreviewKey(winrt::Windows::System::VirtualKey::Right, false, false, false, false));
        co_await NextNativeFrame();
        winrt::check_hresult(g_panel.history.SelectedIndex() == 2 &&
            g_selectedHash == L"pr3-gif-c" &&
            g_activeGif.keyboardSelectedHash == L"pr3-gif-c" &&
            g_activeGif.targetHash == L"pr3-gif-c" ? S_OK : E_FAIL);
        co_await winrt::resume_after(std::chrono::milliseconds(190));
        co_await ui;
        winrt::check_hresult(findLastAnimatedReq(reqMarkRapid, L"pr3-gif-b") == 0 ? S_OK : E_FAIL);
        const auto animReqC = findLastAnimatedReq(reqMarkRapid, L"pr3-gif-c");
        winrt::check_hresult(animReqC != 0 ? S_OK : E_FAIL);
        sendCardAnimated(L"pr3-gif-c", animReqC, animGifPath, animGifSha256, pngPath);
        co_await awaitPlaying(L"pr3-gif-c");
        winrt::check_hresult(countVisibleAnimatedRows() == 1 &&
            FindCard(L"pr3-gif-c")->animatedImage.Visibility() == Visibility::Visible &&
            FindCard(L"pr3-gif-c")->image.Visibility() == Visibility::Collapsed ? S_OK : E_FAIL);

        // 5. 全阻断矩阵（全部从真实 Playing 状态出发，由真实事件入口驱动，零静默跳过）。
        // 5a. 真实滚动滚出可视区（ScrollViewer::ChangeView）必跑必断言：触发 0ms 停播且滚出视口后不复活，滚回后恢复。
        stage = 34085;
        if (!g_panel.historyScroll) BindHistoryScroll();
        winrt::check_hresult(g_panel.historyScroll &&
            g_panel.historyScroll.ScrollableWidth() > 300.0 ? S_OK : E_FAIL);
        g_panel.historyScroll.ChangeView(g_panel.historyScroll.ScrollableWidth(), nullptr, nullptr, true);
        co_await NextNativeFrame();
        co_await NextNativeFrame();
        assertStoppedCleanly(L"pr3-gif-c");
        g_panel.historyScroll.ChangeView(0.0, nullptr, nullptr, true);
        co_await NextNativeFrame();
        co_await winrt::resume_after(std::chrono::milliseconds(180));
        co_await ui;
        co_await NextNativeFrame();
        co_await driveToPlaying(L"pr3-gif-c");

        // 5b. 真实粘贴队列多选切换（ToggleQueueSelectionMode）。
        stage = 34086;
        ToggleQueueSelectionMode();
        assertStoppedCleanly(L"pr3-gif-c");
        ToggleQueueSelectionMode();
        co_await driveToPlaying(L"pr3-gif-c");

        // 5c. 真实标签菜单（addTag.Flyout）全周期阻断 + 期间其他卡海报到达绝不复活。
        stage = 34087;
        {
            const auto addFlyout = g_panel.addTag.Flyout();
            winrt::check_bool(static_cast<bool>(addFlyout));
            addFlyout.ShowAt(g_panel.addTag);
            co_await NextNativeFrame();
            winrt::check_hresult(g_activeGif.menuOpenDepth > 0 ? S_OK : E_FAIL);
            assertStoppedCleanly(L"pr3-gif-c");
            // 菜单打开期间模拟另一张卡片海报加载完成（CompleteCardBitmap -> SyncActiveGifPlayback），绝不可复活播放。
            const auto reqMarkDuringMenu = requests.size();
            co_await loadStaticGifCard(L"pr3-gif-b", L"autoPlayOnFocus", pngPath);
            co_await winrt::resume_after(std::chrono::milliseconds(180));
            co_await ui;
            winrt::check_hresult(findLastAnimatedReq(reqMarkDuringMenu, L"pr3-gif-c") == 0 &&
                g_activeGif.phase == ActiveGifPhase::Idle ? S_OK : E_FAIL);
            addFlyout.Hide();
            co_await NextNativeFrame();
            co_await NextNativeFrame();
            winrt::check_hresult(g_activeGif.menuOpenDepth == 0 ? S_OK : E_FAIL);
        }
        co_await driveToPlaying(L"pr3-gif-c");

        // 5d. 真实卡片右键菜单（OpenSelectedCardMenu）开启与关闭。
        stage = 34088;
        {
            winrt::check_bool(OpenSelectedCardMenu());
            co_await NextNativeFrame();
            winrt::check_hresult(g_activeGif.menuOpenDepth > 0 ? S_OK : E_FAIL);
            assertStoppedCleanly(L"pr3-gif-c");
            if (auto *rowC = FindCard(L"pr3-gif-c"); rowC && rowC->contextMenu) {
                rowC->contextMenu.Hide();
            }
            co_await NextNativeFrame();
            co_await NextNativeFrame();
            winrt::check_hresult(g_activeGif.menuOpenDepth == 0 ? S_OK : E_FAIL);
        }
        co_await driveToPlaying(L"pr3-gif-c");

        // 5e. 原生 Space 阅读器与共享不抢焦预览窗（sharedPreviewVisibility）全周期阻断。
        stage = 34089;
        {
            auto readerBegin = JsonObject::Parse(LR"({"id":9991,"op":"nativeReaderBegin","data":{"generation":99}})");
            ApplyResponse(winrt::to_string(readerBegin.Stringify()));
            assertStoppedCleanly(L"pr3-gif-c");
            auto readerHide = JsonObject::Parse(LR"({"id":9992,"op":"nativeReaderHide","data":{"generation":99}})");
            ApplyResponse(winrt::to_string(readerHide.Stringify()));
        }
        co_await driveToPlaying(L"pr3-gif-c");
        {
            auto sharedShow = JsonObject::Parse(LR"({"id":0,"op":"sharedPreviewVisibility","data":{"visible":true}})");
            ApplyResponse(winrt::to_string(sharedShow.Stringify()));
            assertStoppedCleanly(L"pr3-gif-c");
            const auto reqMarkShared = requests.size();
            SyncActiveGifPlayback();
            co_await winrt::resume_after(std::chrono::milliseconds(180));
            co_await ui;
            winrt::check_hresult(findLastAnimatedReq(reqMarkShared, L"pr3-gif-c") == 0 ? S_OK : E_FAIL);
            auto sharedHide = JsonObject::Parse(LR"({"id":0,"op":"sharedPreviewVisibility","data":{"visible":false}})");
            ApplyResponse(winrt::to_string(sharedHide.Stringify()));
        }
        co_await driveToPlaying(L"pr3-gif-c");

        // 5f. 真实窗口失焦（WM_ACTIVATE WA_INACTIVE）-> 0ms 停播。
        WindowProc(g_panel.window, WM_ACTIVATE, WA_INACTIVE, 0);
        assertStoppedCleanly(L"pr3-gif-c");
        WindowProc(g_panel.window, WM_ACTIVATE, WA_ACTIVE, 0);
        co_await driveToPlaying(L"pr3-gif-c");

        // 5g. 真实运行期减弱动画变更（WM_SETTINGCHANGE SPI_SETCLIENTAREAANIMATION）-> 0ms 停播。
        g_forceReducedMotionForGifTest = true;
        WindowProc(g_panel.window, WM_SETTINGCHANGE, SPI_SETCLIENTAREAANIMATION, 0);
        assertStoppedCleanly(L"pr3-gif-c");
        const auto reqMarkReduced = requests.size();
        SyncActiveGifPlayback();
        co_await winrt::resume_after(std::chrono::milliseconds(180));
        co_await ui;
        winrt::check_hresult(findLastAnimatedReq(reqMarkReduced, L"pr3-gif-c") == 0 &&
            g_activeGif.phase == ActiveGifPhase::Idle ? S_OK : E_FAIL);
        g_forceReducedMotionForGifTest = false;
        WindowProc(g_panel.window, WM_SETTINGCHANGE, SPI_SETCLIENTAREAANIMATION, 0);

        // 5h. 先进入真实 Playing 状态，再真实调用面板隐藏（SetVisible(false)）-> 0ms 停播、底图恢复且隐藏期间不复活；
        //     随后验证 Requesting 态隐藏 + 迟到旧 cardAnimated 回包绝不复活。
        co_await driveToPlaying(L"pr3-gif-c");
        {
            auto *rowC = FindCard(L"pr3-gif-c");
            winrt::check_hresult(g_activeGif.phase == ActiveGifPhase::Playing &&
                rowC->animatedImage.Visibility() == Visibility::Visible &&
                rowC->image.Visibility() == Visibility::Collapsed ? S_OK : E_FAIL);
        }
        SetVisible(false, false, false);
        // 同步 0ms 停播断言必须在 NextNativeFrame 之前成立，随后再经下一帧复验绝不复活。
        assertStoppedCleanly(L"pr3-gif-c");
        co_await NextNativeFrame();
        assertStoppedCleanly(L"pr3-gif-c");
        {
            const auto reqMarkHidden = requests.size();
            SyncActiveGifPlayback();
            co_await winrt::resume_after(std::chrono::milliseconds(180));
            co_await ui;
            winrt::check_hresult(findLastAnimatedReq(reqMarkHidden, L"pr3-gif-c") == 0 &&
                g_activeGif.phase == ActiveGifPhase::Idle ? S_OK : E_FAIL);
        }
        SetVisible(true, true, false);
        co_await AwaitDockRevealForTest();
        co_await NextNativeFrame();
        const auto reqMarkLate = requests.size();
        SyncActiveGifPlayback();
        co_await winrt::resume_after(std::chrono::milliseconds(180));
        co_await ui;
        const auto staleReqId = findLastAnimatedReq(reqMarkLate, L"pr3-gif-c");
        winrt::check_hresult(staleReqId != 0 ? S_OK : E_FAIL);
        SetVisible(false, false, false);
        // 同步 0ms 停播断言必须在 NextNativeFrame 之前成立，随后再经下一帧复验绝不复活。
        assertStoppedCleanly(L"pr3-gif-c");
        co_await NextNativeFrame();
        assertStoppedCleanly(L"pr3-gif-c");
        sendCardAnimated(L"pr3-gif-c", staleReqId, animGifPath, animGifSha256, pngPath);
        co_await NextNativeFrame();
        assertStoppedCleanly(L"pr3-gif-c");
        SetVisible(true, true, false);
        co_await AwaitDockRevealForTest();
        co_await NextNativeFrame();

        // 6. 全程 2500ms 超时覆盖（红线 08）：
        stage = 34090;
        // 6a. 模拟 cardAnimated RPC 丢包无回包超时 -> 复位 Idle、旧回包绝不复活、同目标可立即重试并成功播放。
        g_gifLoadTimeoutMs = 150;
        {
            const auto reqMarkDrop = requests.size();
            SyncActiveGifPlayback();
            co_await winrt::resume_after(std::chrono::milliseconds(180));
            co_await ui;
            const auto droppedReqId = findLastAnimatedReq(reqMarkDrop, L"pr3-gif-c");
            winrt::check_hresult(droppedReqId != 0 && g_activeGif.phase == ActiveGifPhase::Requesting ? S_OK : E_FAIL);
            co_await winrt::resume_after(std::chrono::milliseconds(220));
            co_await ui;
            assertStoppedCleanly(L"pr3-gif-c");
            winrt::check_hresult(g_activeGif.targetHash.empty() ? S_OK : E_FAIL);
            // 迟到丢包回包绝不可复活。
            sendCardAnimated(L"pr3-gif-c", droppedReqId, animGifPath, animGifSha256, pngPath);
            co_await NextNativeFrame();
            assertStoppedCleanly(L"pr3-gif-c");
            // 同一目标可立即重新触发并播放（绝不锁死）。
            g_gifLoadTimeoutMs = kDefaultGifLoadTimeoutMs;
            co_await driveToPlaying(L"pr3-gif-c");
        }

        // 6b. 模拟后台读盘超时 -> 读盘期间即触发超时复位 Idle，迟到读盘绝不复活，恢复后同目标可再播。
        {
            StopActiveGif(false);
            g_gifLoadTimeoutMs = 150;
            g_testGifBackgroundReadDelayMs = 280;
            const auto reqMarkReadTimeout = requests.size();
            SyncActiveGifPlayback();
            co_await winrt::resume_after(std::chrono::milliseconds(180));
            co_await ui;
            const auto slowReqId = findLastAnimatedReq(reqMarkReadTimeout, L"pr3-gif-c");
            winrt::check_hresult(slowReqId != 0 ? S_OK : E_FAIL);
            sendCardAnimated(L"pr3-gif-c", slowReqId, animGifPath, animGifSha256, pngPath);
            co_await winrt::resume_after(std::chrono::milliseconds(220));
            co_await ui;
            assertStoppedCleanly(L"pr3-gif-c");
            // 等后台慢读彻底返回 STA 确认不会复活。
            co_await winrt::resume_after(std::chrono::milliseconds(160));
            co_await ui;
            assertStoppedCleanly(L"pr3-gif-c");
            g_testGifBackgroundReadDelayMs = 0;
            g_gifLoadTimeoutMs = kDefaultGifLoadTimeoutMs;
            co_await driveToPlaying(L"pr3-gif-c");
        }

        // 7. 篡改副本 CNG SHA-256 校验失败拒播（红线 04）。
        stage = 34091;
        {
            StopActiveGif(false);
            std::wstring tamperedSha = animGifSha256;
            tamperedSha.back() = (tamperedSha.back() == L'0') ? L'1' : L'0';
            const auto reqMarkTamper = requests.size();
            SyncActiveGifPlayback();
            co_await winrt::resume_after(std::chrono::milliseconds(180));
            co_await ui;
            const auto tamperReqId = findLastAnimatedReq(reqMarkTamper, L"pr3-gif-c");
            winrt::check_hresult(tamperReqId != 0 ? S_OK : E_FAIL);
            sendCardAnimated(L"pr3-gif-c", tamperReqId, animGifPath, tamperedSha, pngPath);
            co_await winrt::resume_after(std::chrono::milliseconds(160));
            co_await ui;
            assertStoppedCleanly(L"pr3-gif-c");
        }

        // 8. 同路径原位换源（红 A -> 201 帧 L1 绿 B）：强制刷新 row.image 像素为绿 B，绝不残留旧红 A（红线 02）。
        stage = 34092;
        {
            StopActiveGif(false);
            co_await NextNativeFrame();
            // 先采红 A 静态底图基线（避免 RenderTargetBitmap 耗时跨越 140ms 防抖导致错过 reqMarkSwap）。
            auto beforeSwap = std::make_shared<std::pair<std::uint32_t, std::uint32_t>>(0, 0);
            co_await sampleRedGreenPixels(FindCard(L"pr3-gif-a")->image, beforeSwap);
            std::fprintf(stderr, "WinUI PR-3 swap before: red=%u green=%u\n", beforeSwap->first, beforeSwap->second);
            winrt::check_hresult(beforeSwap->first > 0 && beforeSwap->second == 0 ? S_OK : E_FAIL);

            const auto reqMarkSwap = requests.size();
            g_panel.history.SelectedIndex(0);
            UpdateSingleHistorySelection(0);
            NotifyGifKeyboardNavigation();
            co_await winrt::resume_after(std::chrono::milliseconds(220));
            co_await ui;
            const auto swapReqId = findLastAnimatedReq(reqMarkSwap, L"pr3-gif-a");
            std::fprintf(stderr, "WinUI PR-3 swap req: swapReqId=%llu phase=%d\n",
                static_cast<unsigned long long>(swapReqId), static_cast<int>(g_activeGif.phase));
            winrt::check_hresult(swapReqId != 0 ? S_OK : E_FAIL);
            // 模拟同路径原位替换为 201 帧 L1 绿 B：animationPath/Sha256 为空，assetPath 指向新绿图。
            sendCardAnimated(L"pr3-gif-a", swapReqId, L"", L"", greenPosterPath,
                             L"staticPosterOnly", L"tooManyFrames", true, false);
            const auto refreshReqId = FindCard(L"pr3-gif-a")->cardRequestId;
            co_await AwaitCardDetailState(L"pr3-gif-a", refreshReqId, CardDetailState::Ready);
            co_await NextNativeFrame();
            co_await NextNativeFrame();
            auto afterSwap = std::make_shared<std::pair<std::uint32_t, std::uint32_t>>(0, 0);
            co_await sampleRedGreenPixels(FindCard(L"pr3-gif-a")->image, afterSwap);
            std::fprintf(stderr, "WinUI PR-3 swap after: red=%u green=%u pathMatch=%d\n",
                afterSwap->first, afterSwap->second,
                FindCard(L"pr3-gif-a")->committedAssetPath == greenPosterPath ? 1 : 0);
            winrt::check_hresult(FindCard(L"pr3-gif-a")->committedAssetPath == greenPosterPath &&
                FindCard(L"pr3-gif-a")->animatedImage.Visibility() == Visibility::Collapsed &&
                afterSwap->first == 0 && afterSwap->second > 0 ? S_OK : E_FAIL);
        }

        // 9. Level 1 (staticPosterOnly) 聚焦等待 180ms 绝不发 cardAnimated。
        stage = 34093;
        const auto reqMarkL1 = requests.size();
        g_panel.history.SelectedIndex(3);
        UpdateSingleHistorySelection(3);
        NotifyGifKeyboardNavigation();
        co_await winrt::resume_after(std::chrono::milliseconds(180));
        co_await ui;
        winrt::check_hresult(findLastAnimatedReq(reqMarkL1, L"pr3-gif-l1") == 0 &&
            g_activeGif.phase == ActiveGifPhase::Idle &&
            FindCard(L"pr3-gif-l1")->animatedImage.Visibility() == Visibility::Collapsed ? S_OK : E_FAIL);

        // 10. 删除正在播放的卡片：0ms 停播且无悬空状态。
        stage = 34094;
        g_panel.history.SelectedIndex(1);
        UpdateSingleHistorySelection(1);
        NotifyGifKeyboardNavigation();
        co_await driveToPlaying(L"pr3-gif-b");
        RemoveHistoryRow(1);
        winrt::check_hresult(g_activeGif.targetHash != L"pr3-gif-b" &&
            countVisibleAnimatedRows() == 0 ? S_OK : E_FAIL);
        stage = 3408;
    }
    std::fprintf(stderr, "WinUI PR-1/PR-2/PR-3 gif card preview regressions passed: stage=%u\n", stage);
}

extern "C" __declspec(dllexport) int32_t vpaste_winui_test_shell_parity(std::uint32_t *stage) noexcept {
    if (!stage || !g_dispatcher) return E_INVALIDARG;
    // An assertion in an isolated Debug desktop must be captured, not open a dialog.
    _CrtSetReportMode(_CRT_ASSERT, _CRTDBG_MODE_FILE);
    _CrtSetReportFile(_CRT_ASSERT, _CRTDBG_FILE_STDERR);
    auto completion = std::make_shared<std::promise<std::pair<HRESULT, std::uint32_t>>>();
    auto result = completion->get_future();
    if (!g_dispatcher.DispatcherQueue().TryEnqueue([completion] { RunNativeShellRegression(completion); })) return E_FAIL;
    // 综合壳层回归已包含 PR-1/PR-2/PR-3 全真实事件驱动、超时与像素验证场景，放宽常规超时至 60 秒。
    const auto timeout = (GetEnvironmentVariableW(L"VPASTE_WINUI_ARTIFACT_DIR", nullptr, 0) ||
        GetEnvironmentVariableW(L"VPASTE_WINUI_AUXILIARY_ARTIFACT_DIR", nullptr, 0) ||
        GetEnvironmentVariableW(L"VPASTE_WINUI_BATCH1_ARTIFACT_DIR", nullptr, 0))
        ? std::chrono::seconds(90) : std::chrono::seconds(60);
    if (result.wait_for(timeout) != std::future_status::ready) return HRESULT_FROM_WIN32(ERROR_TIMEOUT);
    const auto [status, completedStage] = result.get(); *stage = completedStage;
    return status;
}

extern "C" __declspec(dllexport) int32_t vpaste_winui_test_history_and_queue(
    std::uint8_t const *fixtures, std::size_t fixturesSize, std::uint32_t *stage) noexcept {
    if (!fixtures || !fixturesSize || !stage || !g_dispatcher) return E_INVALIDARG;
    // Test assertions must report to the runner, not block on an invisible
    // Debug CRT dialog when a desktop regression is run unattended.
    _CrtSetReportMode(_CRT_ASSERT, _CRTDBG_MODE_FILE);
    _CrtSetReportFile(_CRT_ASSERT, _CRTDBG_FILE_STDERR);
    auto completion = std::make_shared<std::promise<std::pair<HRESULT, std::uint32_t>>>();
    auto result = completion->get_future();
    // A captured coroutine lambda would outlive its dispatcher closure at the
    // first render await. The named coroutine owns its promise parameter instead.
    if (!g_dispatcher.DispatcherQueue().TryEnqueue([completion,
        files = std::string{reinterpret_cast<char const *>(fixtures), fixturesSize}] {
        RunNativePresentationRegression(completion, files);
    })) return E_FAIL;
    if (result.wait_for(std::chrono::seconds(60)) != std::future_status::ready) {
        return HRESULT_FROM_WIN32(ERROR_TIMEOUT);
    }
    const auto [status, completedStage] = result.get();
    *stage = completedStage;
    return status;
}
// Route real window messages through WinUI rather than calling HandlePreviewKey.
// This stays inside the synthetic test window: no SendInput or global keys.
extern "C" __declspec(dllexport) int32_t vpaste_winui_test_preview_key_route(
    std::uint32_t *stage) noexcept {
    if (!stage || !g_dispatcher) return E_INVALIDARG;
    auto completion = std::make_shared<std::promise<std::pair<HRESULT, std::uint32_t>>>();
    auto result = completion->get_future();
    if (!g_dispatcher.DispatcherQueue().TryEnqueue([completion] {
        static std::vector<std::string> requests;
        static winrt::Microsoft::UI::Dispatching::DispatcherQueueTimer timer{nullptr};
        const auto previous = g_request;
        std::uint32_t currentStage = 1;
        try {
            ApplyResponse(R"({"id":1000,"op":"query","data":{"items":[{"hash":"key-route-test","previewText":"Synthetic keyboard test"}]}})");
            g_panel.root.UpdateLayout();
            WindowProc(g_panel.window, kFocusHistory, 0, 0);
            if (GetForegroundWindow() != g_panel.window) {
                completion->set_value({S_FALSE, 0});
                return;
            }
            requests.clear();
            g_request = +[](const std::uint8_t *bytes, std::size_t size) {
                requests.emplace_back(reinterpret_cast<const char *>(bytes), size);
            };
            timer = g_dispatcher.DispatcherQueue().CreateTimer();
            timer.Interval(std::chrono::milliseconds(150));
            timer.IsRepeating(true);
            timer.Tick([completion, previous, posted = false](auto const &sender, auto const &) mutable {
                try {
                    if (!posted) {
                        // Yield to the input/focus queue before posting keys.
                        if (GetForegroundWindow() != g_panel.window) {
                            sender.Stop();
                            g_request = previous;
                            timer = nullptr;
                            completion->set_value({S_FALSE, 0});
                            return;
                        }
                        const auto focused = winrt::Microsoft::UI::Xaml::Input::FocusManager::GetFocusedElement(g_panel.root.XamlRoot());
                        const auto target = GetFocus();
                        if (!focused || !target || !IsChild(g_panel.window, target)) std::fprintf(stderr,
                            "WinUI posted-key focus: loaded=%d focusState=%d element=%d child=%d\n",
                            g_panel.history.IsLoaded(), static_cast<int>(g_panel.history.FocusState()),
                            static_cast<bool>(focused), target && IsChild(g_panel.window, target));
                        winrt::check_hresult(focused ? S_OK : E_FAIL);
                        winrt::check_hresult(target && IsChild(g_panel.window, target) ? S_OK : E_FAIL);
                        const LPARAM first = 1 | (static_cast<LPARAM>(MapVirtualKeyW(VK_SPACE, MAPVK_VK_TO_VSC)) << 16);
                        winrt::check_bool(PostMessageW(target, WM_KEYDOWN, VK_SPACE, first));
                        winrt::check_bool(PostMessageW(target, WM_KEYDOWN, VK_SPACE, first | (LPARAM{1} << 30)));
                        winrt::check_bool(PostMessageW(target, WM_KEYUP, VK_SPACE, first | (LPARAM{1} << 30) | (LPARAM{1} << 31)));
                        posted = true;
                        return;
                    }
                    const auto toggles = std::count_if(requests.begin(), requests.end(), [](const auto &request) {
                        return winrt::Windows::Data::Json::JsonObject::Parse(winrt::to_hstring(request))
                            .GetNamedString(L"op") == L"previewToggle";
                    });
                    sender.Stop();
                    g_request = previous;
                    completion->set_value({toggles == 1 ? S_OK : E_FAIL, 3});
                } catch (...) {
                    sender.Stop();
                    g_request = previous;
                    completion->set_value({winrt::to_hresult(), posted ? 3 : 2});
                }
                timer = nullptr;
            });
            timer.Start();
        } catch (...) {
            g_request = previous;
            if (timer) timer.Stop();
            timer = nullptr;
            completion->set_value({winrt::to_hresult(), currentStage});
        }
    })) return E_FAIL;
    if (result.wait_for(std::chrono::seconds(10)) != std::future_status::ready) {
        return HRESULT_FROM_WIN32(ERROR_TIMEOUT);
    }
    const auto [status, completedStage] = result.get();
    *stage = completedStage;
    return status;
}

winrt::Windows::Foundation::IAsyncAction RunBatch2RegressionTests(
    std::shared_ptr<std::promise<std::pair<HRESULT, std::uint32_t>>> completion) {
    using namespace vpaste::winui;
    using namespace winrt::Microsoft::UI::Xaml;
    using namespace winrt::Microsoft::UI::Xaml::Controls;
    using namespace winrt::Windows::Data::Json;
    std::uint32_t stage = 2000;
    std::vector<std::string> failures;
    const auto previousRequest = g_request;
    static std::vector<std::string> requests;
    requests.clear();

    try {
        g_request = +[](const std::uint8_t *bytes, std::size_t size) {
            requests.emplace_back(reinterpret_cast<const char *>(bytes), size);
        };
        // 注意：SendRequest 在 g_request == nullptr 时返回 0，因此在 stage=2007 暂时置空 g_request 验证防卡死逻辑。

        // 2001: FilterEditor 保持空白名称必填拦截，且 SetLanguage 支持热更新不丢失草稿。
        stage = 2001;
        {
            Border host;
            host.Width(360); host.Height(480);
            std::vector<JsonObject> editorReqs;
            FilterEditor editor{
                [&](std::wstring const &op, JsonObject payload) {
                    payload.Insert(L"op", JsonValue::CreateStringValue(op));
                    payload.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(editorReqs.size() + 1)));
                    editorReqs.push_back(payload);
                    return static_cast<std::uint64_t>(editorReqs.size());
                },
                [](JsonArray const &) {}};
            const LanguageScope language;
            UseLanguage(true);
            auto root = editor.TestLoad(JsonObject::Parse(LR"({"id":"","name":"","filter":{"itemType":"Image"}})"));
            g_panel.root.Children().Append(host);
            host.Child(root);
            co_await NextNativeFrame();
            editor.TestName(L"   ");
            editor.TestSave();
            const auto save = std::find_if(editorReqs.begin(), editorReqs.end(), [](auto const &req) {
                return req.GetNamedString(L"op") == L"filtersSave";
            });
            if (save == editorReqs.end() || editor.TestName() != L"New filter" ||
                save->GetNamedObject(L"tab").GetNamedString(L"name") != editor.TestName() || !editor.IsOpen()) {
                failures.push_back("filter_editor_blank_name_should_save_visible_default");
            }
            UseLanguage(false);
            editor.RefreshLanguage();
            if (editor.TestTitle() != L"添加标签" && editor.TestTitle() != L"编辑标签") {
                failures.push_back("filter_editor_set_language_no_effect");
            }
            host.Child(nullptr);
            std::uint32_t hostIndex = 0;
            if (g_panel.root.Children().IndexOf(host, hostIndex)) g_panel.root.Children().RemoveAt(hostIndex);
        }

        // 2002: 超长文本写入搜索框应正常保留并发送完整查询请求，不得截断或静默丢弃。
        stage = 2002;
        {
            SetVisible(true, false);
            g_panel.search.Visibility(Visibility::Visible);
            std::wstring long500;
            long500.reserve(520);
            for (int i = 0; i < 10; ++i) long500 += L"abcdefghijklmnopqrstuvwxyz0123456789_ABCDEFGHIJKLM";
            g_panel.search.Text(winrt::hstring{long500});
            co_await NextNativeFrame();
            const auto reqBefore = requests.size();
            RequestHistory();
            if (requests.size() != reqBefore + 1 || SearchText().size() != long500.size()) {
                failures.push_back("long_search_query_truncated_or_dropped");
            }
            SetSearchText(L"");
            if (g_searchTimer) g_searchTimer.Stop();
            g_panel.search.Visibility(Visibility::Collapsed);
            co_await NextNativeFrame();
        }

        // 2003: QueueView 内联清空确认条。
        stage = 2003;
        {
            Border queueHost; queueHost.Padding(vpaste::winui::UniformThickness(12));
            g_panel.xamlSource.Content(queueHost); ResizeIsland();
            co_await TestBatch2QueueControls(queueHost, failures);
            g_panel.xamlSource.Content(g_panel.dockHost); ResizeIsland();
            co_await NextNativeFrame();
        }

        // 2004: Reader SVG 加载、图像像素宽度防放大/限高、以及 SetAppearance 同步刷新 DWM 暗色标志。
        stage = 2004;
        co_await TestBatch2ReaderControls(failures);

        // 2005: OnboardingView::Update 语言切换应触发重绘 + nativeTutorialOpen 应自动退出现有标签管理器和弹框。
        stage = 2005;
        {
            const LanguageScope language;
            UseLanguage(false);
            SetTagManagerActive(true);
            co_await NextNativeFrame();
            ApplyResponse(R"({"op":"nativeTutorialOpen","data":{"session":77,"ready":true,"preview":true,"mac":false,"shortcut":"Alt+V","items":[],"filters":[{"id":"text","name":"📝 文本","enabled":false},{"id":"image","name":"🖼️ 图片","enabled":false},{"id":"link","name":"🔗 链接","enabled":false},{"id":"file","name":"📁 文件","enabled":false},{"id":"color","name":"🎨 颜色","enabled":false}]}})");
            co_await NextNativeFrame();
            if (g_panel.tagManagerViewActive) {
                failures.push_back("tutorial_open_left_tag_manager_covering_screen");
            }
            const auto zhTitle = g_panel.onboarding ? g_panel.onboarding->TestWelcomeTitle() : winrt::hstring{};
            UseLanguage(true);
            ApplyResponse(R"({"op":"nativeTutorialState","data":{"session":77,"ready":true,"preview":true,"mac":false,"shortcut":"Alt+V","items":[],"filters":[{"id":"text","name":"📝 Text","enabled":false},{"id":"image","name":"🖼️ Image","enabled":false},{"id":"link","name":"🔗 Link","enabled":false},{"id":"file","name":"📁 File","enabled":false},{"id":"color","name":"🎨 Color","enabled":false}]}})");
            co_await NextNativeFrame();
            const auto enTitle = g_panel.onboarding ? g_panel.onboarding->TestWelcomeTitle() : winrt::hstring{};
            if (zhTitle == enTitle || enTitle.empty()) {
                failures.push_back("onboarding_update_ignored_language_change");
            }
            if (g_panel.onboarding) (void)g_panel.onboarding->CancelPreview();
            RemoveTutorial();
            SetTagManagerActive(false);
        }

        // 2006: TrayWindow Update 深色模式应同步刷新 DWM 暗色标题栏属性。
        stage = 2006;
        {
            ApplyResponse(R"({"op":"nativeTrayShow","data":{"anchor":[300,300,300,300],"workArea":[0,0,640,480],"monitorArea":[0,0,640,480],"dpiScale":1,"paused":false,"theme":"light","textScale":1,"updateReady":false}})");
            co_await NextNativeFrame();
            ApplyResponse(R"({"op":"nativeTrayState","data":{"paused":false,"theme":"dark","textScale":1,"updateReady":false}})");
            BOOL trayDark = FALSE;
            if (!g_panel.trayWindow || !g_panel.trayWindow->Handle() ||
                FAILED(DwmGetWindowAttribute(g_panel.trayWindow->Handle(), DWMWA_USE_IMMERSIVE_DARK_MODE, &trayDark, sizeof(trayDark))) || !trayDark) {
                failures.push_back("tray_theme_dwm_sync_stale");
            }
            ApplyResponse(R"({"op":"nativeTrayState","data":{"paused":false,"theme":"light","textScale":1,"updateReady":false}})");
            BOOL trayLightDarkAttr = TRUE;
            if (!g_panel.trayWindow || !g_panel.trayWindow->Handle() ||
                FAILED(DwmGetWindowAttribute(g_panel.trayWindow->Handle(), DWMWA_USE_IMMERSIVE_DARK_MODE, &trayLightDarkAttr, sizeof(trayLightDarkAttr))) || trayLightDarkAttr) {
                failures.push_back("tray_theme_dwm_sync_stale_to_light");
            }
            if (g_panel.trayWindow) ShowWindow(g_panel.trayWindow->Handle(), SW_HIDE);
        }

        // 2007: SendRequest 返回 0 时不可永久卡死 g_historyLoading 且不可抹零 g_latestHistoryRequestId；
        // 且已有卡片同条件刷新失败时不清空可见历史。
        stage = 2007;
        {
            SetVisible(true, false);
            ApplyResponse(R"({"id":9002,"op":"query","data":{"items":[{"hash":"keep-on-err","itemType":"Text","previewText":"Stay visible"}],"hasMore":true,"nextId":5,"nextTime":500}})");
            co_await NextNativeFrame();
            const auto savedLatestReq = g_latestHistoryRequestId;
            const auto savedCallback = g_request;
            g_request = nullptr;
            RequestMoreHistory(false);
            const bool failedPage = !g_historyLoading && g_historyView.pageFailed;
            RequestHistory();
            const bool stuckLoading = g_historyLoading;
            const bool clobberedId = g_latestHistoryRequestId == 0 && savedLatestReq != 0;
            g_request = savedCallback;
            if (stuckLoading || clobberedId || !failedPage) {
                failures.push_back("send_request_zero_locks_loading_or_clobbers_id");
            }

            // 同条件下后台刷新失败应保留已有卡片。
            RequestHistory();
            JsonObject refreshErr;
            refreshErr.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(g_latestHistoryRequestId)));
            refreshErr.Insert(L"op", JsonValue::CreateStringValue(L"query"));
            refreshErr.Insert(L"error", JsonValue::CreateStringValue(L"Transient query error"));
            ApplyResponse(winrt::to_string(refreshErr.Stringify()));
            if (g_hashes.empty() || g_hashes.front() != L"keep-on-err") {
                failures.push_back("refresh_error_wiped_existing_history");
            }
        }

        // 2008: SearchCompositionChanged(true) IME 组合输入期间切换 Tab，发出的 query 不应含未提交拼音草稿。
        stage = 2008;
        {
            g_panel.search.Text(L"committed");
            SearchCompositionChanged(false, L"committed");
            if (g_searchTimer) g_searchTimer.Stop();
            SearchCompositionChanged(true, L"committed nihao");
            g_panel.search.Text(L"committed nihao");
            const auto before = requests.size();
            RequestHistory();
            if (requests.size() != before || SearchText() != L"committed nihao")
                failures.push_back("ime_composing_text_leaked_to_query");
            SearchCompositionChanged(false, L"");
            g_panel.search.Text(L"");
            if (g_searchTimer) g_searchTimer.Stop();
        }

        // 2009: tags 回复若未影响当前选中标签，且已有历史请求，不应额外重复发出 RequestHistory()。
        stage = 2009;
        {
            SelectBuiltinCategory(0, false);
            g_tagIds = {10}; g_tagNames = {L"Alpha"};
            RebuildTagFilter();
            RequestHistory();
            const auto before = requests.size();
            ApplyResponse(R"({"id":9003,"op":"tags","data":{"items":[{"id":10,"name":"Alpha"},{"id":11,"name":"Beta"}]}})");
            const auto queryCount = std::count_if(requests.begin() + before, requests.end(), [](auto const &bytes) {
                return JsonObject::Parse(winrt::to_hstring(bytes)).GetNamedString(L"op") == L"query";
            });
            if (queryCount > 0) {
                failures.push_back("unchanged_tags_triggered_redundant_query");
            }
        }

        // 2010: 删除中间第 2 项或最后一项后刷新，未找到原 hash 时应停在 min(deletedIndex, size - 1)。
        stage = 2010;
        {
            ApplyResponse(R"({"id":9004,"op":"query","data":{"items":[{"hash":"d0","itemType":"Text"},{"hash":"d1","itemType":"Text"},{"hash":"d2","itemType":"Text"}]}})");
            co_await NextNativeFrame();
            g_panel.history.SelectedIndex(2);
            g_selectedHash = L"d2";
            RequestHistory();
            JsonObject afterDelete;
            afterDelete.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(g_latestHistoryRequestId)));
            afterDelete.Insert(L"op", JsonValue::CreateStringValue(L"query"));
            afterDelete.Insert(L"data", JsonObject::Parse(LR"({"items":[{"hash":"d0","itemType":"Text"},{"hash":"d1","itemType":"Text"}]})"));
            ApplyResponse(winrt::to_string(afterDelete.Stringify()));
            if (g_selectedHash != L"d1" || g_panel.history.SelectedIndex() != 1) {
                failures.push_back("delete_last_card_jumped_to_zero");
            }
        }

        // 2011: clipboardItemEdited 把多选和单选归位状态从 previousHash 迁移到新 hash。
        stage = 2011;
        {
            ApplyResponse(R"({"id":9005,"op":"query","data":{"items":[{"hash":"edit-old","itemType":"Text"}]}})");
            co_await NextNativeFrame();
            g_selectedHash = L"edit-old";
            if (!g_queueSelectionMode) ToggleQueueSelectionMode();
            g_queueSelectedHashes = {L"edit-old"};
            ApplyResponse(R"({"id":0,"op":"clipboardItemEdited","data":{"previousHash":"edit-old","hash":"edit-new"}})");
            if (g_queueSelectedHashes != std::vector<std::wstring>{L"edit-new"}) {
                failures.push_back("clipboard_item_edited_left_stale_hash");
            }
            if (g_queueSelectionMode) ToggleQueueSelectionMode();
            if (g_selectedHash != L"edit-new") {
                failures.push_back("clipboard_item_edited_left_stale_return_hash");
            }
        }

        // 2012: queueStateUpdate 带 active=false 时应关闭队列管理视图。
        stage = 2012;
        {
            SetQueueViewActive(true);
            co_await NextNativeFrame();
            ApplyResponse(R"({"id":0,"op":"queueStateUpdate","data":{"active":false,"busy":false,"capacity":100,"revision":99,"items":[],"error":null,"undoHash":null}})");
            co_await NextNativeFrame();
            if (g_queueViewActive) {
                failures.push_back("queue_inactive_update_did_not_close_view");
                SetQueueViewActive(false);
            }
        }

        // 2013: query 摘要自带 isRichText=true 时，rows[0].isRichText 应在细节加载前即为 true。
        stage = 2013;
        {
            ApplyResponse(R"({"id":9006,"op":"query","data":{"items":[{"hash":"rich-summary","itemType":"Text","isRichText":true,"previewText":"Rich"}]}})");
            co_await NextNativeFrame();
            if (g_panel.rows.empty() || !g_panel.rows.front().isRichText) {
                failures.push_back("history_row_missing_is_rich_text_flag");
            }
        }

        // 2014: queryMore 翻页与隐藏状态刷新不可覆写置顶预览令牌 g_latestPreviewRequestId。
        stage = 2014;
        {
            SetVisible(true, false);
            ApplyResponse(R"({"id":9007,"op":"query","data":{"items":[{"hash":"pv-0","itemType":"Text"}],"hasMore":true,"nextId":1,"nextTime":100}})");
            co_await NextNativeFrame();
            (void)SendRequest(L"previewToggle", L"pv-0");
            const auto pinnedToken = g_latestPreviewRequestId;
            RequestMoreHistory(false);
            JsonObject moreResp;
            moreResp.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(g_latestHistoryRequestId)));
            moreResp.Insert(L"op", JsonValue::CreateStringValue(L"queryMore"));
            moreResp.Insert(L"data", JsonObject::Parse(LR"({"items":[{"hash":"pv-1","itemType":"Text"}],"hasMore":false})"));
            ApplyResponse(winrt::to_string(moreResp.Stringify()));
            if (g_latestPreviewRequestId != pinnedToken) {
                failures.push_back("query_more_clobbered_pinned_preview_token");
            }
            SetVisible(false, false);
            g_latestPreviewRequestId = pinnedToken;
            RequestHistory();
            JsonObject bgResp;
            bgResp.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(g_latestHistoryRequestId)));
            bgResp.Insert(L"op", JsonValue::CreateStringValue(L"query"));
            bgResp.Insert(L"data", JsonObject::Parse(LR"({"items":[{"hash":"pv-bg","itemType":"Text"},{"hash":"pv-0","itemType":"Text"}]})"));
            ApplyResponse(winrt::to_string(bgResp.Stringify()));
            if (g_latestPreviewRequestId != pinnedToken) {
                failures.push_back("hidden_background_query_clobbered_pinned_preview_token");
            }
            SetVisible(true, false);
        }

        // 2015: kSetLanguage 应同步清理 renderedItems/更新卡片类型文本，kSetTheme/ActualThemeChanged 传播到弹窗，
        // historyReset 应刷新开启着的 TagManager，分类/标签切换后记录聚焦恢复。
        stage = 2015;
        {
            ApplyResponse(R"({"id":9008,"op":"query","data":{"items":[{"hash":"lang-1","itemType":"Text","previewText":"Lang check"}]}})");
            co_await NextNativeFrame();
            WindowProc(g_panel.window, kSetLanguage, 1, 0);
            if (g_panel.rows.empty() || g_panel.rows.front().type.Text() != L"Text") {
                failures.push_back("language_switch_did_not_update_existing_cards");
            }
            WindowProc(g_panel.window, kSetLanguage, 0, 0);
            if (g_panel.rows.empty() || g_panel.rows.front().type.Text() != L"文本") {
                failures.push_back("language_switch_back_zh_did_not_update_existing_cards");
            }
            // 测试 kSetTheme 对 reader 标题栏和打开的 filterEditor 语言/主题同步生效。
            if (g_panel.filterEditor) {
                g_panel.filterEditor->Show(g_panel.addTag, JsonObject::Parse(LR"({"id":"","name":"","filter":{}})"),
                    g_panel.root.RequestedTheme(), g_panel.root);
                co_await NextNativeFrame();
                WindowProc(g_panel.window, kSetLanguage, 1, 0);
                if (g_panel.filterEditor->TestTitle() != L"Add Tab" && g_panel.filterEditor->TestTitle() != L"Edit Tab") {
                    failures.push_back("kset_language_did_not_update_open_filter_editor");
                }
                WindowProc(g_panel.window, kSetTheme, 1, 0);
                co_await NextNativeFrame();
                WindowProc(g_panel.window, kSetTheme, 2, 0);
                if (g_panel.filterEditor->TestRoot().RequestedTheme() != ElementTheme::Dark) {
                    failures.push_back("panel_kset_theme_filter_editor_stale");
                }
                g_panel.filterEditor->Hide();
            } else {
                WindowProc(g_panel.window, kSetTheme, 1, 0);
                co_await NextNativeFrame();
                WindowProc(g_panel.window, kSetTheme, 2, 0);
            }
            if (g_panel.reader) {
                auto readerOpen = JsonObject::Parse(LR"({"op":"nativeReader","data":{"generation":91,"kind":"text","text":"Theme sync check","rect":{"x":80,"y":80,"width":400,"height":240},"durationMs":0,"easing":[0.22,1,0.36,1]}})");
                g_panel.reader->Receive(readerOpen);
                co_await NextNativeFrame();
                BOOL readerDark = FALSE;
                const auto readerHwnd = reinterpret_cast<HWND>(vpaste::winui::ReaderWindowHandle());
                if (!readerHwnd || FAILED(DwmGetWindowAttribute(readerHwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &readerDark, sizeof(readerDark))) || !readerDark) {
                    failures.push_back("panel_kset_theme_reader_dwm_stale");
                }
                g_panel.reader->Receive(JsonObject::Parse(LR"({"op":"nativeReaderHide","data":{"generation":92}})"));
            }
            WindowProc(g_panel.window, kSetTheme, 0, 0);
            WindowProc(g_panel.window, kSetLanguage, 0, 0);

            // historyReset 应自动刷新打开着的 tagManager。
            SetTagManagerActive(true);
            co_await NextNativeFrame();
            const auto beforeResetReq = requests.size();
            ApplyResponse(R"({"op":"historyReset","data":{}})");
            const bool refreshedTagManager = std::any_of(requests.begin() + beforeResetReq, requests.end(), [](auto const &bytes) {
                return JsonObject::Parse(winrt::to_hstring(bytes)).GetNamedString(L"op") == L"tagsList";
            });
            if (!refreshedTagManager) {
                failures.push_back("history_reset_did_not_refresh_active_tag_manager");
            }
            SetTagManagerActive(false);

            // SelectBuiltinCategory(1, true) 应调度 kFocusHistory。
            MSG msg{};
            while (PeekMessageW(&msg, g_panel.window, kFocusHistory, kFocusHistory, PM_REMOVE)) {}
            SelectBuiltinCategory(1, true);
            const bool posted = PeekMessageW(&msg, g_panel.window, kFocusHistory, kFocusHistory, PM_NOREMOVE) != FALSE;
            if (!posted) {
                failures.push_back("select_category_did_not_return_focus_to_history");
            }
            while (PeekMessageW(&msg, g_panel.window, kFocusHistory, kFocusHistory, PM_REMOVE)) {}
            SelectBuiltinCategory(0, false);

            // 2016: 点击分类筛选导致旧聚焦卡片被 ApplyResponse 移除后，焦点不得回落到“Windows 使用引导”等顶栏按钮。
            stage = 2016;
            ActiveHistoryForTest activeHistory;
            if (g_panel.appActions) {
                ApplyResponse(R"({"id":0,"op":"appState","data":{"developerMode":true,"update":{"revision":0,"status":"disabled","portable":false,"availableVersion":null}}})");
            }
            SetVisible(true, false, false);
            co_await NextNativeFrame();
            SelectBuiltinCategory(0, false);
            RequestHistory();
            {
                auto r1 = JsonObject::Parse(LR"({"op":"query","data":{"items":[{"hash":"cat-a-1","itemType":"Text","previewText":"Cat A"}],"hasMore":false}})");
                r1.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(g_latestHistoryRequestId)));
                ApplyResponse(winrt::to_string(r1.Stringify()));
            }
            co_await NextNativeFrame();
            WindowProc(g_panel.window, kFocusHistory, 1, 0);
            co_await NextNativeFrame();
            // 模拟鼠标切换分类触发 SelectionChanged -> 期间 kFocusHistory 先落到旧卡 -> 随后 query 替换旧卡（包含非空与空结果场景）
            g_panel.filter.SelectedItem(g_panel.filter.Items().GetAt(1));
            co_await NextNativeFrame();
            {
                auto r2 = JsonObject::Parse(LR"({"op":"query","data":{"items":[{"hash":"cat-b-1","itemType":"Text","previewText":"Cat B"}],"hasMore":false}})");
                r2.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(g_latestHistoryRequestId)));
                ApplyResponse(winrt::to_string(r2.Stringify()));
            }
            co_await NextNativeFrame();
            const auto focusedAfterReplace = Input::FocusManager::GetFocusedElement(g_panel.root.XamlRoot());
            const auto focusedDep = focusedAfterReplace.try_as<DependencyObject>();
            const auto focusedName = focusedDep ? Automation::AutomationProperties::GetName(focusedDep) : L"";
            if (!focusedAfterReplace || MainInputArea(focusedAfterReplace) != InputArea::History) {
                std::fprintf(stderr, "BATCH2_FOCUS_DIAG: replace focusedName=%ls area=%d\n",
                    focusedName.c_str(), static_cast<int>(MainInputArea(focusedAfterReplace)));
                failures.push_back("category_click_lost_history_focus_to_header");
            }
            // 再切回全部分类且返回空结果，确认焦点也不应滑进顶栏按钮（如 Windows 使用引导）
            g_panel.filter.SelectedItem(g_panel.filter.Items().GetAt(0));
            co_await NextNativeFrame();
            {
                auto r3 = JsonObject::Parse(LR"({"op":"query","data":{"items":[],"hasMore":false}})");
                r3.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(g_latestHistoryRequestId)));
                ApplyResponse(winrt::to_string(r3.Stringify()));
            }
            co_await NextNativeFrame();
            const auto focusedAfterEmpty = Input::FocusManager::GetFocusedElement(g_panel.root.XamlRoot());
            const auto emptyDep = focusedAfterEmpty.try_as<DependencyObject>();
            const auto emptyName = emptyDep ? Automation::AutomationProperties::GetName(emptyDep) : L"";
            if (!focusedAfterEmpty || MainInputArea(focusedAfterEmpty) != InputArea::History) {
                std::fprintf(stderr, "BATCH2_FOCUS_DIAG: empty focusedName=%ls area=%d\n",
                    emptyName.c_str(), static_cast<int>(MainInputArea(focusedAfterEmpty)));
                failures.push_back("empty_category_lost_history_focus_to_header");
            }
            SetVisible(false, false, false);
        }

        // 2017: 标签右键内嵌向下展开、卡片右键解除 ContextFlyout 混用、RefreshTags SWR 缓存保留与无加载态 ToolTip 回归。
        stage = 2017;
        {
            SetVisible(true, false, false);
            co_await NextNativeFrame();
            ApplyFilters(JsonArray::Parse(LR"([{"id":"ctx-filter","name":"Ctx Filter","filter":{}}])"));
            g_recordTagsLoaded = false;
            g_recordTagsFailed = false;
            RefreshTags();
            auto tagsOk = JsonObject::Parse(LR"({"op":"tags","data":{"items":[{"id":77,"name":"Ctx Tag"}]}})");
            tagsOk.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(g_latestTagsRequestId)));
            ApplyResponse(winrt::to_string(tagsOk.Stringify()));
            co_await NextNativeFrame();
            const auto prevTagsReq = g_latestTagsRequestId;
            RefreshTags();
            if (!(g_latestTagsRequestId > prevTagsReq && g_recordTagsLoaded && !g_recordTagsFailed && g_tagIds.size() == 1)) {
                failures.push_back("refresh_tags_did_not_preserve_swr_cache");
            }
            for (auto const &tabId : std::array<std::wstring, 2>{L"ctx-filter", RecordTabId(77)}) {
                const auto tab = DynamicTab(tabId);
                const auto tabMenu = DynamicTabMenu(tab);
                if (!tab || tab.ContextFlyout() || !tabMenu || !tabMenu.ShouldConstrainToRootBounds() ||
                    tabMenu.Placement() != Controls::Primitives::FlyoutPlacementMode::BottomEdgeAlignedLeft) {
                    failures.push_back("dynamic_tab_menu_not_in_root_bottom_left");
                }
            }
            RequestHistory();
            auto cardResp = JsonObject::Parse(LR"({"op":"query","data":{"items":[{"hash":"ctx-img","itemType":"Image","previewText":""},{"hash":"ctx-color","itemType":"Color","previewText":"#0B86FF"}],"hasMore":false}})");
            cardResp.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(g_latestHistoryRequestId)));
            ApplyResponse(winrt::to_string(cardResp.Stringify()));
            co_await NextNativeFrame();
            if (g_panel.rows.size() >= 2) {
                const auto imgMenu = EnsureCardContextMenu(g_panel.rows[0], g_hashes[0]);
                const auto colorMenu = EnsureCardContextMenu(g_panel.rows[1], g_hashes[1]);
                if (!imgMenu || g_panel.rows[0].surface.ContextFlyout() || imgMenu.ShouldConstrainToRootBounds() ||
                    imgMenu.Placement() != Controls::Primitives::FlyoutPlacementMode::TopEdgeAlignedLeft) {
                    failures.push_back("card_menu_context_flyout_or_placement_invalid");
                }
                if (!g_panel.rows[0].menu.exportImage || ToolTipService::GetToolTip(g_panel.rows[0].menu.exportImage) ||
                    !g_panel.rows[1].menu.colors || ToolTipService::GetToolTip(g_panel.rows[1].menu.colors)) {
                    failures.push_back("card_actions_retained_loading_tooltip");
                }
                g_panel.history.SelectedIndex(0);
                g_selectedHash = g_hashes[0];
                if (!OpenSelectedCardMenu()) {
                    failures.push_back("open_selected_card_menu_failed");
                } else {
                    co_await NextNativeFrame();
                    if (!imgMenu.IsOpen()) failures.push_back("open_selected_card_menu_did_not_open");
                    SetVisible(false, false, false);
                    for (int frame = 0; frame < 30 && imgMenu.IsOpen(); ++frame) co_await NextNativeFrame();
                    if (imgMenu.IsOpen()) failures.push_back("set_visible_false_did_not_hide_card_menu");
                }
            } else {
                failures.push_back("ctx_regression_cards_missing");
            }
            SetVisible(false, false, false);
        }

        // 2018: 隐藏期 listen_new_clipboard 预渲染占用了 cardRequested 后，打开面板（含 preserveRenderedHistory 与 retainedRows）
        // 仍会针对缺图 Link 卡片补发 syncLinkPreviews，且不重复闪烁已有图 Link 或非 Link 卡片。
        stage = 2018;
        {
            ApplyBehavior(R"({"linkAutoPreview":true})");
            SetVisible(false, false, false);
            co_await NextNativeFrame();

            auto hiddenQueryPayload = JsonObject::Parse(LR"({
                "items":[
                    {"hash":"hidden-link-pending","itemType":"Link","previewText":"https://pending.example/a","linkResource":""},
                    {"hash":"hidden-link-ready","itemType":"Link","previewText":"https://ready.example/b","linkResource":"C:\\cache\\ready.png:preview"},
                    {"hash":"hidden-img-keep","itemType":"Image","previewText":""}
                ],
                "hasMore":false
            })");
            auto sendHiddenQuery = [&](std::uint64_t queryId) {
                JsonObject resp;
                resp.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(queryId)));
                resp.Insert(L"op", JsonValue::CreateStringValue(L"query"));
                resp.Insert(L"data", JsonObject::Parse(hiddenQueryPayload.Stringify()));
                ApplyResponse(winrt::to_string(resp.Stringify()));
            };

            RequestHistory(true);
            sendHiddenQuery(g_latestHistoryRequestId);
            co_await NextNativeFrame();
            if (g_panel.rows.size() < 3 || g_panel.cardRequested.size() < 3) {
                failures.push_back("hidden_link_preview_setup_rows_missing");
            } else {
                // 模拟隐藏期间触发了 ContainerContentChanging 发出了首次 card 请求（后端因 visible==false 丢弃入队）。
                if (!g_panel.cardRequested[0]) {
                    g_panel.cardRequested[0] = true;
                    RequestCardDetails(g_hashes[0]);
                }
                if (!g_panel.cardRequested[1]) {
                    g_panel.cardRequested[1] = true;
                    RequestCardDetails(g_hashes[1]);
                }
                if (!g_panel.cardRequested[2]) {
                    g_panel.cardRequested[2] = true;
                    RequestCardDetails(g_hashes[2]);
                }
                // 模拟卡 0 回包尚无图，卡 1 已有图呈现。
                const auto hiddenCardRequest = g_panel.rows[0].cardRequestId;
                winrt::Microsoft::UI::Xaml::Media::Imaging::BitmapImage readyBitmap;
                g_panel.rows[1].image.Source(readyBitmap);
                g_panel.rows[1].image.Visibility(Visibility::Visible);
                SetCardDetailState(g_panel.rows[1], CardDetailState::Ready);
                SetCardDetailState(g_panel.rows[2], CardDetailState::Ready);

                if (g_panel.rows[0].linkPreviewSyncSession != 0) {
                    failures.push_back("hidden_card_request_marked_visible_sync_session");
                }

                // 模拟带 preserveRenderedHistory 的热唤醒打开：即使热同步先让位于正在进行的 query，
                // ApplyResponse 命中 preserveRenderedHistory 时也必须发出 syncLinkPreviews。
                g_panel.dockFramePresented = true;
                g_historyLoading = true;
                const auto beforeShow = requests.size();
                SetVisible(true, false, false);
                co_await NextNativeFrame();
                RequestHistory(false);
                sendHiddenQuery(g_latestHistoryRequestId);
                co_await NextNativeFrame();

                JsonObject lateCard;
                lateCard.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(hiddenCardRequest)));
                lateCard.Insert(L"op", JsonValue::CreateStringValue(L"card"));
                lateCard.Insert(L"data", JsonObject::Parse(LR"({"hash":"hidden-link-pending","displayTitle":"Hidden snapshot"})"));
                ApplyResponse(winrt::to_string(lateCard.Stringify()));
                co_await NextNativeFrame();

                std::uint64_t syncReqId = 0;
                std::vector<std::wstring> syncedHashes;
                for (auto it = requests.begin() + beforeShow; it != requests.end(); ++it) {
                    const auto req = JsonObject::Parse(winrt::to_hstring(*it));
                    if (req.GetNamedString(L"op", L"") == L"syncLinkPreviews") {
                        for (auto const &item : req.GetNamedArray(L"hashes", JsonArray{})) {
                            syncedHashes.emplace_back(item.GetString());
                            if (item.GetString() == L"hidden-link-pending")
                                syncReqId = static_cast<std::uint64_t>(req.GetNamedNumber(L"id"));
                        }
                    }
                }
                if (std::find(syncedHashes.begin(), syncedHashes.end(), L"hidden-link-pending") == syncedHashes.end()) {
                    failures.push_back("preserve_rendered_history_skipped_missing_link_sync");
                }
                if (std::find(syncedHashes.begin(), syncedHashes.end(), L"hidden-link-ready") != syncedHashes.end()) {
                    failures.push_back("sync_re_requested_already_visible_link_preview");
                }
                if (std::find(syncedHashes.begin(), syncedHashes.end(), L"hidden-img-keep") != syncedHashes.end()) {
                    failures.push_back("sync_requested_non_link_card");
                }

                // 回包更新标题后，同一次打开会话再次命中 preserveRenderedHistory 不应反复重发。
                JsonObject syncResp;
                syncResp.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(syncReqId)));
                syncResp.Insert(L"op", JsonValue::CreateStringValue(L"syncLinkPreviews"));
                syncResp.Insert(L"data", JsonObject::Parse(LR"({
                    "items":[{
                        "hash":"hidden-link-pending",
                        "displayText":"Pending Title",
                        "displayTitle":"Pending Title",
                        "displaySubtitle":"https://pending.example/a",
                        "imageKind":"",
                        "cardPixelWidth":480,
                        "assetPath":"",
                        "dimensions":""
                    }]
                })"));
                ApplyResponse(winrt::to_string(syncResp.Stringify()));
                if (g_panel.rows[0].preview.Text() != L"Pending Title") {
                    failures.push_back("sync_link_previews_did_not_update_card_title");
                }
                const auto beforeDuplicateQuery = requests.size();
                RequestHistory(false);
                sendHiddenQuery(g_latestHistoryRequestId);
                co_await NextNativeFrame();
                const bool repeatedInSameSession = std::any_of(requests.begin() + beforeDuplicateQuery, requests.end(), [](auto const &bytes) {
                    return JsonObject::Parse(winrt::to_hstring(bytes)).GetNamedString(L"op", L"") == L"syncLinkPreviews";
                });
                if (repeatedInSameSession) {
                    failures.push_back("same_session_repeated_sync_link_previews");
                }

                // The same row survives a different query, but the old view's work does not.
                auto retainedFrame = g_panel.rows[0].frame;
                SetSearchText(L"pending");
                RequestHistory(false);
                sendHiddenQuery(g_latestHistoryRequestId);
                co_await NextNativeFrame();
                const auto switchedSync = g_panel.rows[0].linkPreviewSyncRequest;
                if (!switchedSync || switchedSync == syncReqId || g_panel.rows[0].frame != retainedFrame) {
                    failures.push_back("changed_search_did_not_resubmit_retained_link");
                }
                RequestCardDetails(g_hashes[0], true, true);
                const auto retryCardRequest = g_panel.rows[0].cardRequestId;
                const auto retainedTitle = g_panel.rows[0].preview.Text();
                syncResp.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(switchedSync)));
                syncResp.Insert(L"data", JsonObject::Parse(LR"({"items":[{"hash":"hidden-link-pending","displayTitle":"Stale title"}]})"));
                ApplyResponse(winrt::to_string(syncResp.Stringify()));
                if (g_panel.rows[0].cardRequestId != retryCardRequest || g_panel.rows[0].linkPreviewSyncRequest ||
                    g_panel.rows[0].preview.Text() != retainedTitle) {
                    failures.push_back("old_sync_response_overrode_new_card_request");
                }
                JsonObject retryCard;
                retryCard.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(retryCardRequest)));
                retryCard.Insert(L"op", JsonValue::CreateStringValue(L"card"));
                retryCard.Insert(L"data", JsonObject::Parse(LR"({"hash":"hidden-link-pending","displayTitle":"Retried title","linkScheduled":true})"));
                ApplyResponse(winrt::to_string(retryCard.Stringify()));
                if (g_panel.rows[0].preview.Text() != L"Retried title") {
                    failures.push_back("new_card_retry_was_not_applied");
                }

                // 再次关闭并新插入记录触发 retainedRows 复用（hidden-link-pending 顺延到下标 1 保持 cardRequestId != 0）：
                // 重新打开时仍必须在新会话中触发 syncLinkPreviews。
                SetVisible(false, false, false);
                co_await NextNativeFrame();
                g_historyLoading = true;
                SetVisible(true, false, false);
                co_await NextNativeFrame();
                RequestHistory(false);
                const auto afterReopenBeforeQuery = requests.size();
                JsonObject retainedResp;
                retainedResp.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(g_latestHistoryRequestId)));
                retainedResp.Insert(L"op", JsonValue::CreateStringValue(L"query"));
                retainedResp.Insert(L"data", JsonObject::Parse(LR"({
                    "items":[
                        {"hash":"newer-text-top","itemType":"Text","previewText":"New Top"},
                        {"hash":"hidden-link-pending","itemType":"Link","previewText":"https://pending.example/a","linkResource":""}
                    ],
                    "hasMore":false
                })"));
                ApplyResponse(winrt::to_string(retainedResp.Stringify()));
                co_await NextNativeFrame();
                bool retainedSynced = false;
                for (auto it = requests.begin() + afterReopenBeforeQuery; it != requests.end(); ++it) {
                    const auto req = JsonObject::Parse(winrt::to_hstring(*it));
                    if (req.GetNamedString(L"op", L"") == L"syncLinkPreviews") {
                        for (auto const &item : req.GetNamedArray(L"hashes", JsonArray{})) {
                            if (item.GetString() == L"hidden-link-pending") retainedSynced = true;
                        }
                    }
                }
                if (!retainedSynced) {
                    failures.push_back("retained_link_row_failed_to_sync_on_reopen");
                }

                // 最后验证无新 query 的纯热唤醒显示（仅 SetVisible(true) 投递 kSyncVisibleLinkPreviews）也能主动补抓缺图链接。
                SetVisible(false, false, false);
                co_await NextNativeFrame();
                g_historyLoading = false;
                const auto beforeHotShow = requests.size();
                SetVisible(true, false, false);
                co_await NextNativeFrame();
                co_await NextNativeFrame();
                bool hotShowSynced = false;
                for (auto it = requests.begin() + beforeHotShow; it != requests.end(); ++it) {
                    const auto req = JsonObject::Parse(winrt::to_hstring(*it));
                    if (req.GetNamedString(L"op", L"") == L"syncLinkPreviews") {
                        for (auto const &item : req.GetNamedArray(L"hashes", JsonArray{})) {
                            if (item.GetString() == L"hidden-link-pending") hotShowSynced = true;
                        }
                    }
                }
                if (!hotShowSynced) {
                    failures.push_back("hot_show_without_query_did_not_sync_missing_link");
                }
            }
            SetVisible(false, false, false);
        }
    } catch (winrt::hresult_error const &err) {
        failures.push_back("exception_hr_" + std::to_string(static_cast<unsigned>(err.code())) + "_stage_" + std::to_string(stage));
    } catch (...) {
        failures.push_back("unknown_exception_stage_" + std::to_string(stage));
    }

    g_request = previousRequest;
    for (auto const &item : failures) {
        std::fprintf(stderr, "BATCH2_REGRESSION_FAILURE: %s\n", item.c_str());
    }
    std::fprintf(stderr, "BATCH2_REGRESSION_SUMMARY: total_failures=%zu\n", failures.size());
    completion->set_value({failures.empty() ? S_OK : E_FAIL, failures.empty() ? stage : 2999});
}

extern "C" __declspec(dllexport) int32_t vpaste_winui_test_batch2_regressions(std::uint32_t *stage) noexcept {
    if (!stage || !g_dispatcher) return E_INVALIDARG;
    _CrtSetReportMode(_CRT_ASSERT, _CRTDBG_MODE_FILE);
    _CrtSetReportFile(_CRT_ASSERT, _CRTDBG_FILE_STDERR);
    auto completion = std::make_shared<std::promise<std::pair<HRESULT, std::uint32_t>>>();
    auto result = completion->get_future();
    if (!g_dispatcher.DispatcherQueue().TryEnqueue([completion] {
        RunBatch2RegressionTests(completion);
    })) return E_FAIL;
    if (result.wait_for(std::chrono::seconds(30)) != std::future_status::ready) {
        return HRESULT_FROM_WIN32(ERROR_TIMEOUT);
    }
    const auto [status, completedStage] = result.get();
    *stage = completedStage;
    return status;
}

winrt::fire_and_forget RunStage1DiagnosticsProbe(
    std::wstring logPath,
    std::shared_ptr<std::promise<std::pair<HRESULT, std::uint32_t>>> completion) {
    std::uint32_t stage = 3001;
    try {
        // 3001: 校验脱敏清洗函数与轮转路径推导（不劈断 UTF-8，去除控制字符/换行）。
        const auto sanitized = vpaste::winui::SanitizeDiagnosticText("line1\r\nline2\t\x01ok", 64);
        winrt::check_hresult(sanitized == "line1 line2 ok" ? S_OK : E_FAIL);
        const auto prevPath = vpaste::winui::PreviousDiagnosticsLogPath(logPath);
        winrt::check_hresult(prevPath.ends_with(L".prev.log") ? S_OK : E_FAIL);

        // 3002: 校验独立日志写入器达到上限后自动轮转为 .prev.log。
        stage = 3002;
        {
            const std::wstring rotatePath = logPath + L".rotate-test.log";
            const std::wstring rotatePrev = vpaste::winui::PreviousDiagnosticsLogPath(rotatePath);
            DeleteFileW(rotatePath.c_str());
            DeleteFileW(rotatePrev.c_str());
            vpaste::winui::DiagnosticsLogger bounded;
            bounded.SetPath(rotatePath, 160);
            winrt::check_hresult(bounded.WriteLine("probe_one", "payload=alpha_0123456789") ? S_OK : E_FAIL);
            winrt::check_hresult(bounded.WriteLine("probe_two", "payload=beta_0123456789") ? S_OK : E_FAIL);
            winrt::check_hresult(GetFileAttributesW(rotatePrev.c_str()) != INVALID_FILE_ATTRIBUTES ? S_OK : E_FAIL);
            DeleteFileW(rotatePath.c_str());
            DeleteFileW(rotatePrev.c_str());
        }

        // 3003: 校验主窗口类已移除 COLOR_WINDOW + 1 背景画刷且绝未设置 WS_EX_NOREDIRECTIONBITMAP。
        stage = 3003;
        winrt::check_hresult(g_panel.window != nullptr ? S_OK : E_UNEXPECTED);
        const auto classBrush = GetClassLongPtrW(g_panel.window, GCLP_HBRBACKGROUND);
        winrt::check_hresult(classBrush == 0 ? S_OK : E_FAIL);
        const auto exStyle = GetWindowLongPtrW(g_panel.window, GWL_EXSTYLE);
        winrt::check_hresult((exStyle & WS_EX_NOREDIRECTIONBITMAP) == 0 ? S_OK : E_FAIL);

        // 3004: 校验停靠态与标签管理态 WM_ERASEBKGND 均返回 1 且不崩溃。
        stage = 3004;
        SetVisible(false, false, false);
        const auto dockErase = SendMessageW(g_panel.window, WM_ERASEBKGND, 0, 0);
        winrt::check_hresult(dockErase == 1 ? S_OK : E_FAIL);
        SetTagManagerActive(true);
        co_await NextNativeFrame();
        HDC screenDc = GetDC(g_panel.window);
        const auto mgmtErase = SendMessageW(g_panel.window, WM_ERASEBKGND, reinterpret_cast<WPARAM>(screenDc), 0);
        if (screenDc) ReleaseDC(g_panel.window, screenDc);
        winrt::check_hresult(mgmtErase == 1 ? S_OK : E_FAIL);
        SetTagManagerActive(false);
        co_await NextNativeFrame();

        // 3005: 合成发送 WM_POWERBROADCAST(PBT_APMSUSPEND -> PBT_APMRESUMEAUTOMATIC) 并触发首次 SetVisible(true)，
        // 验证纯原子状态机正常流转且仅在首次显示时写入一次 power_resume_first_show 诊断日志。
        stage = 3005;
        g_powerLifecycle.Reset();
        SetVisible(false, false, false);
        winrt::check_hresult(SendMessageW(g_panel.window, WM_POWERBROADCAST, PBT_APMSUSPEND, 0) == TRUE ? S_OK : E_FAIL);
        const auto suspendedSnap = g_powerLifecycle.Snapshot(GetTickCount64());
        winrt::check_hresult(suspendedSnap.suspended && suspendedSnap.suspendCount == 1 && !suspendedSnap.pendingFirstShow ? S_OK : E_FAIL);
        winrt::check_hresult(SendMessageW(g_panel.window, WM_POWERBROADCAST, PBT_APMRESUMEAUTOMATIC, 0) == TRUE ? S_OK : E_FAIL);
        const auto resumedSnap = g_powerLifecycle.Snapshot(GetTickCount64());
        winrt::check_hresult(!resumedSnap.suspended && resumedSnap.resumeCount == 1 && resumedSnap.pendingFirstShow ? S_OK : E_FAIL);

        SetVisible(true, true, false);
        co_await NextNativeFrame();
        const auto afterShowSnap = g_powerLifecycle.Snapshot(GetTickCount64());
        winrt::check_hresult(!afterShowSnap.pendingFirstShow ? S_OK : E_FAIL);

        // 二次隐藏再显示不应重复标记 pendingFirstShow。
        SetVisible(false, false, false);
        SetVisible(true, true, false);
        co_await NextNativeFrame();
        SetVisible(false, false, false);

        completion->set_value({S_OK, stage});
    } catch (winrt::hresult_error const &err) {
        completion->set_value({err.code(), stage});
    } catch (...) {
        completion->set_value({E_FAIL, stage});
    }
}

extern "C" __declspec(dllexport) int32_t vpaste_winui_test_stage1_diagnostics(
    const wchar_t *logPath, std::uint32_t *stage) noexcept {
    if (!logPath || !stage || !g_dispatcher) return E_INVALIDARG;
    _CrtSetReportMode(_CRT_ASSERT, _CRTDBG_MODE_FILE);
    _CrtSetReportFile(_CRT_ASSERT, _CRTDBG_FILE_STDERR);
    auto completion = std::make_shared<std::promise<std::pair<HRESULT, std::uint32_t>>>();
    auto result = completion->get_future();
    std::wstring pathCopy(logPath);
    if (!g_dispatcher.DispatcherQueue().TryEnqueue([pathCopy = std::move(pathCopy), completion] {
        RunStage1DiagnosticsProbe(pathCopy, completion);
    })) return E_FAIL;
    if (result.wait_for(std::chrono::seconds(30)) != std::future_status::ready) {
        return HRESULT_FROM_WIN32(ERROR_TIMEOUT);
    }
    const auto [status, completedStage] = result.get();
    *stage = completedStage;
    return status;
}

winrt::fire_and_forget RunMaterialTunerProbe(
    std::wstring artifactDir,
    std::shared_ptr<std::promise<std::pair<HRESULT, std::uint32_t>>> completion) noexcept {
    using namespace winrt::Microsoft::UI::Xaml;
    using namespace winrt::Microsoft::UI::Xaml::Controls;
    using namespace winrt::Windows::Data::Json;
    using namespace winrt::Windows::Storage;
    std::uint32_t stage = 4001;
    std::vector<std::string> requests;
    const auto savedRequest = g_request;
    static std::vector<std::string> *probeRequests = nullptr;
    probeRequests = &requests;
    g_request = [](const std::uint8_t *bytes, std::size_t length) {
        if (probeRequests && bytes && length) {
            probeRequests->emplace_back(reinterpret_cast<const char *>(bytes), length);
        }
    };
    struct RestoreRequest {
        PanelRequest original;
        ~RestoreRequest() {
            g_request = original;
            probeRequests = nullptr;
        }
    } restoreRequest{savedRequest};

    try {
        // 4001: 先确保主面板显示，再校验 TestAppActionsControls（含 8 个 DEV 按钮、materialTuner 图标与高亮态）。
        stage = 4001;
        SetVisible(true, true, false);
        co_await NextNativeFrame();
        co_await vpaste::winui::TestAppActionsControls(g_panel.root, stage);

        // 4002: 启用主面板 developerMode=true、注入演示卡片并校验新正式默认外观（Light + Dark）与抓图。
        stage = 4002;
        ApplyResponse(R"({"op":"appState","data":{"developerMode":true,"languageCode":"Chinese","themePreview":"light","update":{"revision":0,"status":"disabled","portable":false,"availableVersion":null}}})");
        RequestHistory();
        ApplyResponse("{\"op\":\"query\",\"id\":" + std::to_string(g_latestQueryId) +
            R"(,"data":{"total":3,"hasMore":false,"items":[
            {"id":101,"hash":"tuner-1","itemType":"Text","preview":"WinUI 3 正式默认主面板材质与透明度验证卡片","source":"vPaste","time":1765245600000,"favorite":true,"tags":[],"isRichText":false},
            {"id":102,"hash":"tuner-2","itemType":"Link","preview":"https://vpaste.app/docs/winui-acrylic","source":"Edge","time":1765245540000,"favorite":false,"tags":[],"isRichText":false},
            {"id":103,"hash":"tuner-3","itemType":"Color","preview":"#3B82F6","source":"Figma","time":1765245480000,"favorite":false,"tags":[],"isRichText":false}
        ]}})");
        WindowProc(g_panel.window, kSetTheme, 1, 0);
        co_await NextNativeFrame();
        co_await NextNativeFrame();
        if (!vpaste::winui::HighContrastEnabled()) {
            const auto lightGrad = g_panel.header.Background().try_as<Media::LinearGradientBrush>();
            winrt::check_hresult(lightGrad && lightGrad.GradientStops().Size() == 2 &&
                lightGrad.GradientStops().GetAt(0).Color().A == 179 &&
                lightGrad.GradientStops().GetAt(1).Color().A == 51 &&
                g_panel.headerDivider.Visibility() == Visibility::Visible &&
                g_panel.headerHighlight.Visibility() == Visibility::Visible &&
                g_panel.canvasOverlay.Visibility() == Visibility::Collapsed &&
                !g_panel.rows.empty() &&
                g_panel.rows[0].surface.Background().as<Media::SolidColorBrush>().Color().A == 230 &&
                g_panel.rows[0].surface.ReadLocalValue(Controls::Border::BorderBrushProperty()) == DependencyProperty::UnsetValue() &&
                g_panel.rows[0].surface.BorderBrush().as<Media::SolidColorBrush>().Color().A < 64 ? S_OK : E_FAIL);
            if (g_panel.acrylicBackdrop) {
                const auto r = g_panel.acrylicBackdrop->TestAppliedRecipe();
                winrt::check_hresult(r && r->mode == vpaste::winui::AcrylicMaterialMode::Custom &&
                    std::fabs(r->luminosityOpacity - 0.58f) < 1e-4f &&
                    std::fabs(r->tintOpacity - 0.14f) < 1e-4f &&
                    r->tintColor.R == 0xF4 && r->tintColor.G == 0xF6 && r->tintColor.B == 0xF4 ? S_OK : E_FAIL);
            }
        }
        if (!artifactDir.empty()) {
            CreateDirectoryW(artifactDir.c_str(), nullptr);
            const auto folder = co_await StorageFolder::GetFolderFromPathAsync(artifactDir);
            co_await CaptureNativeViewWithBackdrop(
                g_panel.root, folder, L"default-panel-light.png",
                winrt::Windows::UI::Color{255, 214, 224, 236});
        }
        WindowProc(g_panel.window, kSetTheme, 2, 0);
        co_await NextNativeFrame();
        co_await NextNativeFrame();
        if (!vpaste::winui::HighContrastEnabled()) {
            winrt::check_hresult(g_panel.header.Background().as<Media::SolidColorBrush>().Color().A == 0 &&
                g_panel.headerDivider.Visibility() == Visibility::Collapsed &&
                g_panel.headerHighlight.Visibility() == Visibility::Collapsed &&
                g_panel.canvasOverlay.Visibility() == Visibility::Collapsed &&
                !g_panel.rows.empty() &&
                g_panel.rows[0].surface.Background().as<Media::SolidColorBrush>().Color().A == 255 ? S_OK : E_FAIL);
            if (g_panel.acrylicBackdrop) {
                const auto r = g_panel.acrylicBackdrop->TestAppliedRecipe();
                winrt::check_hresult(r && r->mode == vpaste::winui::AcrylicMaterialMode::Default ? S_OK : E_FAIL);
            }
        }
        if (!artifactDir.empty()) {
            const auto folder = co_await StorageFolder::GetFolderFromPathAsync(artifactDir);
            co_await CaptureNativeViewWithBackdrop(
                g_panel.root, folder, L"default-panel-dark.png",
                winrt::Windows::UI::Color{255, 22, 26, 33});
        }
        WindowProc(g_panel.window, kSetTheme, 1, 0);
        co_await NextNativeFrame();

        // 4003: 定位 DEV 胶囊工具栏中的 materialTuner 按钮并真实 Invoke 点击。
        stage = 4003;
        const auto devButtons = g_panel.appActions->DeveloperButtons();
        Button tunerButton{nullptr};
        for (const auto &btn : devButtons) {
            if (winrt::unbox_value<winrt::hstring>(btn.Tag()) == L"materialTuner") {
                tunerButton = btn;
                break;
            }
        }
        winrt::check_hresult(tunerButton && tunerButton.Visibility() == Visibility::Visible ? S_OK : E_FAIL);
        requests.clear();
        Automation::Peers::FrameworkElementAutomationPeer::CreatePeerForElement(tunerButton)
            .GetPattern(Automation::Peers::PatternInterface::Invoke)
            .as<Automation::Provider::IInvokeProvider>()
            .Invoke();
        winrt::check_hresult(!requests.empty() ? S_OK : E_FAIL);
        const auto reqJson = JsonObject::Parse(winrt::to_hstring(requests.back()));
        winrt::check_hresult(reqJson.GetNamedString(L"op") == L"appTool" &&
            reqJson.GetNamedString(L"argument") == L"materialTuner" ? S_OK : E_FAIL);
        const auto reqId = static_cast<std::uint64_t>(reqJson.GetNamedNumber(L"id"));
        ApplyResponse("{\"id\":" + std::to_string(reqId) +
            ",\"op\":\"appTool\",\"data\":{\"developerMode\":true,\"languageCode\":\"Chinese\",\"themePreview\":\"light\",\"update\":{\"revision\":0,\"status\":\"disabled\",\"portable\":false,\"availableVersion\":null}}}");
        co_await NextNativeFrame();
        co_await NextNativeFrame();

        // 4004: 校验 AcrylicTunerWindow 句柄有效、IsWindowVisible == TRUE、尺寸与坐标完全落在可见工作区 rcWork 内。
        stage = 4004;
        winrt::check_hresult(g_panel.acrylicTuner != nullptr ? S_OK : E_FAIL);
        const HWND tunerHwnd = g_panel.acrylicTuner->Handle();
        winrt::check_hresult(tunerHwnd != nullptr && IsWindow(tunerHwnd) != FALSE ? S_OK : E_FAIL);
        winrt::check_hresult(IsWindowVisible(tunerHwnd) != FALSE ? S_OK : E_FAIL);
        RECT rect{};
        winrt::check_bool(GetWindowRect(tunerHwnd, &rect));
        MONITORINFO mi{sizeof(MONITORINFO)};
        winrt::check_bool(GetMonitorInfoW(MonitorFromWindow(tunerHwnd, MONITOR_DEFAULTTONEAREST), &mi));
        const LONG width = rect.right - rect.left;
        const LONG height = rect.bottom - rect.top;
        std::fprintf(stderr, "WinUI material tuner rect=(%ld,%ld)-(%ld,%ld) size=%ldx%ld work=(%ld,%ld)-(%ld,%ld)\n",
            rect.left, rect.top, rect.right, rect.bottom, width, height,
            mi.rcWork.left, mi.rcWork.top, mi.rcWork.right, mi.rcWork.bottom);
        winrt::check_hresult(width >= 340 && height >= 400 &&
            rect.left >= mi.rcWork.left && rect.top >= mi.rcWork.top &&
            rect.right <= mi.rcWork.right && rect.bottom <= mi.rcWork.bottom ? S_OK : E_FAIL);
        winrt::check_hresult(g_panel.acrylicTuner->LockEnabled() &&
            g_panel.appActions->MaterialTunerActive() ? S_OK : E_FAIL);
        if (g_panel.acrylicBackdrop) {
            winrt::check_hresult(g_panel.acrylicBackdrop->TestInputActive() ? S_OK : E_FAIL);
        }

        // 4005: 校验调参浮窗初始值对齐新正式默认（SystemDefault 极淡灰边），切预设（方案2 SoftGlass）验证并抓图，再切回预设0验证干净恢复无亮白边残留。
        stage = 4005;
        {
            auto const &initLight = g_panel.acrylicTuner->ProfileFor(false);
            winrt::check_hresult(initLight.mode == vpaste::winui::AcrylicMaterialMode::Custom &&
                initLight.headerTopOpacityPct == 70 && initLight.headerBottomOpacityPct == 20 &&
                initLight.cardOpacityPct == 90 &&
                initLight.cardBorderStyle == vpaste::winui::CardBorderStyle::SystemDefault ? S_OK : E_FAIL);
        }
        g_panel.acrylicTuner->ApplyPresetForTest(3);
        co_await NextNativeFrame();
        co_await NextNativeFrame();
        if (!vpaste::winui::HighContrastEnabled() && !g_panel.rows.empty()) {
            winrt::check_hresult(
                g_panel.rows[0].surface.BorderBrush().as<Media::SolidColorBrush>().Color().A == 180
                    ? S_OK : E_FAIL);
        }
        if (!artifactDir.empty()) {
            CreateDirectoryW(artifactDir.c_str(), nullptr);
            const auto folder = co_await StorageFolder::GetFolderFromPathAsync(artifactDir);
            co_await CaptureNativeViewWithBackdrop(
                g_panel.root, folder, L"dev-toolbar-main-panel.png",
                winrt::Windows::UI::Color{255, 226, 232, 240});
            co_await CaptureNativeView(
                g_panel.acrylicTuner->RootElement(), folder, L"acrylic-tuner-window.png");
        }
        // 验证从 SoftGlass 切回正式默认（SystemDefault）后卡片描边干净恢复，不残留 1px 亮白边。
        g_panel.acrylicTuner->ApplyPresetForTest(0);
        co_await NextNativeFrame();
        if (!vpaste::winui::HighContrastEnabled() && !g_panel.rows.empty()) {
            winrt::check_hresult(
                g_panel.acrylicTuner->ProfileFor(false).cardBorderStyle == vpaste::winui::CardBorderStyle::SystemDefault &&
                g_panel.rows[0].surface.ReadLocalValue(Controls::Border::BorderBrushProperty()) == DependencyProperty::UnsetValue() &&
                g_panel.rows[0].surface.BorderBrush().as<Media::SolidColorBrush>().Color().A < 64
                    ? S_OK : E_FAIL);
        }

        // 4006: 验证点击右上角 ×（WM_CLOSE）转为 Hide()，自动解除锁定并取消 DEV 按钮高亮。
        stage = 4006;
        SendMessageW(tunerHwnd, WM_CLOSE, 0, 0);
        co_await NextNativeFrame();
        winrt::check_hresult(IsWindow(tunerHwnd) != FALSE && IsWindowVisible(tunerHwnd) == FALSE &&
            !g_panel.acrylicTuner->LockEnabled() &&
            !g_panel.appActions->MaterialTunerActive() ? S_OK : E_FAIL);

        // 4007: 再次点击 DEV 按钮，验证浮窗重新显示且恢复锁定与高亮。
        stage = 4007;
        requests.clear();
        Automation::Peers::FrameworkElementAutomationPeer::CreatePeerForElement(tunerButton)
            .GetPattern(Automation::Peers::PatternInterface::Invoke)
            .as<Automation::Provider::IInvokeProvider>()
            .Invoke();
        const auto reqJson2 = JsonObject::Parse(winrt::to_hstring(requests.back()));
        const auto reqId2 = static_cast<std::uint64_t>(reqJson2.GetNamedNumber(L"id"));
        ApplyResponse("{\"id\":" + std::to_string(reqId2) +
            ",\"op\":\"appTool\",\"data\":{\"developerMode\":true,\"languageCode\":\"Chinese\",\"themePreview\":\"light\",\"update\":{\"revision\":0,\"status\":\"disabled\",\"portable\":false,\"availableVersion\":null}}}");
        co_await NextNativeFrame();
        winrt::check_hresult(IsWindowVisible(tunerHwnd) != FALSE &&
            g_panel.acrylicTuner->LockEnabled() &&
            g_panel.appActions->MaterialTunerActive() ? S_OK : E_FAIL);

        // 收尾清理
        g_panel.acrylicTuner->Hide();
        SetVisible(false, false, false);
        co_await NextNativeFrame();
        completion->set_value({S_OK, stage});
    } catch (winrt::hresult_error const &err) {
        std::fprintf(stderr, "WinUI material tuner probe failed at stage %u: 0x%08X %s\n",
            stage, static_cast<unsigned>(err.code()), winrt::to_string(err.message()).c_str());
        completion->set_value({err.code(), stage});
    } catch (...) {
        completion->set_value({E_FAIL, stage});
    }
}

extern "C" __declspec(dllexport) int32_t vpaste_winui_test_material_tuner(
    const wchar_t *artifactDir, std::uint32_t *stage) noexcept {
    if (!stage || !g_dispatcher) return E_INVALIDARG;
    _CrtSetReportMode(_CRT_ASSERT, _CRTDBG_MODE_FILE);
    _CrtSetReportFile(_CRT_ASSERT, _CRTDBG_FILE_STDERR);
    auto completion = std::make_shared<std::promise<std::pair<HRESULT, std::uint32_t>>>();
    auto result = completion->get_future();
    std::wstring dirCopy = artifactDir ? std::wstring(artifactDir) : std::wstring{};
    if (!g_dispatcher.DispatcherQueue().TryEnqueue([dirCopy = std::move(dirCopy), completion] {
        RunMaterialTunerProbe(dirCopy, completion);
    })) return E_FAIL;
    if (result.wait_for(std::chrono::seconds(45)) != std::future_status::ready) {
        return HRESULT_FROM_WIN32(ERROR_TIMEOUT);
    }
    const auto [status, completedStage] = result.get();
    *stage = completedStage;
    return status;
}

bool ProfilesEqual(
    vpaste::winui::PanelMaterialProfile const &a,
    vpaste::winui::PanelMaterialProfile const &b) noexcept {
    return a.mode == b.mode
        && std::fabs(a.luminosityOpacity - b.luminosityOpacity) < 1e-9
        && std::fabs(a.tintOpacity - b.tintOpacity) < 1e-9
        && a.tintR == b.tintR && a.tintG == b.tintG && a.tintB == b.tintB
        && a.headerGradientEnabled == b.headerGradientEnabled
        && a.headerTopOpacityPct == b.headerTopOpacityPct
        && a.headerBottomOpacityPct == b.headerBottomOpacityPct
        && a.headerBottomDivider == b.headerBottomDivider
        && a.headerTopHighlight == b.headerTopHighlight
        && a.canvasOverlayEnabled == b.canvasOverlayEnabled
        && a.canvasTopOpacityPct == b.canvasTopOpacityPct
        && a.canvasBottomOpacityPct == b.canvasBottomOpacityPct
        && a.cardOpacityPct == b.cardOpacityPct
        && a.cardBorderStyle == b.cardBorderStyle;
}

winrt::fire_and_forget RunTransparencySliderProbe(
    std::shared_ptr<std::promise<std::pair<HRESULT, std::uint32_t>>> completion) noexcept {
    using namespace winrt::Microsoft::UI::Xaml;
    using namespace winrt::Microsoft::UI::Xaml::Controls;
    std::uint32_t stage = 5001;
    try {
        // 5001: 校验 MaterialProfileForTransparency 在浅/深色下的数学曲线、clamp 与 t=50==Default 不变量。
        stage = 5001;
        for (const bool dark : {false, true}) {
            winrt::check_hresult(ProfilesEqual(
                vpaste::winui::MaterialProfileForTransparency(50, dark),
                vpaste::winui::DefaultPanelMaterialProfile(dark)) ? S_OK : E_FAIL);
            winrt::check_hresult(ProfilesEqual(
                vpaste::winui::MaterialProfileForTransparency(-25, dark),
                vpaste::winui::MaterialProfileForTransparency(0, dark)) ? S_OK : E_FAIL);
            winrt::check_hresult(ProfilesEqual(
                vpaste::winui::MaterialProfileForTransparency(160, dark),
                vpaste::winui::MaterialProfileForTransparency(100, dark)) ? S_OK : E_FAIL);
        }
        {
            const auto light0 = vpaste::winui::MaterialProfileForTransparency(0, false);
            const auto light5 = vpaste::winui::MaterialProfileForTransparency(5, false);
            const auto light25 = vpaste::winui::MaterialProfileForTransparency(25, false);
            const auto light100 = vpaste::winui::MaterialProfileForTransparency(100, false);
            winrt::check_hresult(
                light0.mode == vpaste::winui::AcrylicMaterialMode::Custom &&
                std::fabs(light0.luminosityOpacity - 1.00) < 1e-6 &&
                std::fabs(light0.tintOpacity - 1.00) < 1e-6 &&
                light0.tintR == 0xF4 && light0.tintG == 0xF6 && light0.tintB == 0xF4 &&
                !light0.headerGradientEnabled && !light0.headerBottomDivider && !light0.headerTopHighlight &&
                light0.headerTopOpacityPct == 0 && light0.headerBottomOpacityPct == 0 &&
                !light0.canvasOverlayEnabled && light0.cardOpacityPct == 100 &&
                light0.cardBorderStyle == vpaste::winui::CardBorderStyle::SystemDefault
                    ? S_OK : E_FAIL);
            winrt::check_hresult(
                light5.headerGradientEnabled && light5.headerBottomDivider && light5.headerTopHighlight &&
                light5.headerTopOpacityPct == 97 && light5.headerBottomOpacityPct == 89 &&
                light5.cardOpacityPct == 99
                    ? S_OK : E_FAIL);
            winrt::check_hresult(
                light25.mode == vpaste::winui::AcrylicMaterialMode::Custom &&
                std::fabs(light25.luminosityOpacity - 0.82) < 1e-6 &&
                std::fabs(light25.tintOpacity - 0.35) < 1e-6 &&
                light25.headerGradientEnabled && light25.headerTopOpacityPct == 85 &&
                light25.headerBottomOpacityPct == 45 && light25.cardOpacityPct == 96
                    ? S_OK : E_FAIL);
            winrt::check_hresult(
                light100.mode == vpaste::winui::AcrylicMaterialMode::Custom &&
                std::fabs(light100.luminosityOpacity - 0.36) < 1e-6 &&
                std::fabs(light100.tintOpacity - 0.06) < 1e-6 &&
                light100.headerGradientEnabled && light100.headerTopOpacityPct == 55 &&
                light100.headerBottomOpacityPct == 12 && light100.cardOpacityPct == 82
                    ? S_OK : E_FAIL);

            const auto dark0 = vpaste::winui::MaterialProfileForTransparency(0, true);
            const auto dark25 = vpaste::winui::MaterialProfileForTransparency(25, true);
            const auto dark100 = vpaste::winui::MaterialProfileForTransparency(100, true);
            winrt::check_hresult(
                dark0.mode == vpaste::winui::AcrylicMaterialMode::Custom &&
                std::fabs(dark0.luminosityOpacity - 1.00) < 1e-6 &&
                std::fabs(dark0.tintOpacity - 1.00) < 1e-6 &&
                dark0.tintR == 0x1C && dark0.tintG == 0x20 && dark0.tintB == 0x26 &&
                !dark0.headerGradientEnabled && !dark0.canvasOverlayEnabled &&
                dark0.cardOpacityPct == 100 &&
                dark0.cardBorderStyle == vpaste::winui::CardBorderStyle::SystemDefault
                    ? S_OK : E_FAIL);
            winrt::check_hresult(
                dark25.mode == vpaste::winui::AcrylicMaterialMode::Custom &&
                std::fabs(dark25.luminosityOpacity - 0.98) < 1e-6 &&
                std::fabs(dark25.tintOpacity - 0.575) < 1e-6 &&
                dark25.cardOpacityPct == 100
                    ? S_OK : E_FAIL);
            winrt::check_hresult(
                dark100.mode == vpaste::winui::AcrylicMaterialMode::Custom &&
                std::fabs(dark100.luminosityOpacity - 0.64) < 1e-6 &&
                std::fabs(dark100.tintOpacity - 0.22) < 1e-6 &&
                dark100.tintR == 0x12 && dark100.tintG == 0x16 && dark100.tintB == 0x1D &&
                !dark100.headerGradientEnabled && !dark100.canvasOverlayEnabled &&
                dark100.cardOpacityPct == 90 &&
                dark100.cardBorderStyle == vpaste::winui::CardBorderStyle::SystemDefault
                    ? S_OK : E_FAIL);
        }

        // 5002: 注入演示卡片，验证配置应用、浅/深色主题联动、以及 SetForceInputActive 预览点亮与清理。
        stage = 5002;
        SetVisible(true, true, false);
        co_await NextNativeFrame();
        RequestHistory();
        ApplyResponse("{\"op\":\"query\",\"id\":" + std::to_string(g_latestQueryId) +
            R"(,"data":{"total":1,"hasMore":false,"items":[
            {"id":201,"hash":"trans-1","itemType":"Text","preview":"Transparency slider XAML probe","source":"vPaste","time":1765245600000,"favorite":false,"tags":[],"isRichText":false}
        ]}})");
        SetVisible(false, false, false);
        co_await NextNativeFrame();

        winrt::check_hresult(vpaste_winui_set_transparency(25));
        WindowProc(g_panel.window, kSetTheme, 1, 0);
        co_await NextNativeFrame();
        const bool contrast = vpaste::winui::HighContrastEnabled();
        if (!contrast && !g_panel.rows.empty()) {
            const auto grad = g_panel.header.Background().try_as<Media::LinearGradientBrush>();
            winrt::check_hresult(grad && grad.GradientStops().Size() == 2 &&
                grad.GradientStops().GetAt(0).Color().A == vpaste::winui::MaterialPercentToAlpha(85) &&
                grad.GradientStops().GetAt(1).Color().A == vpaste::winui::MaterialPercentToAlpha(45) &&
                g_panel.rows[0].surface.Background().as<Media::SolidColorBrush>().Color().A == vpaste::winui::MaterialPercentToAlpha(96)
                    ? S_OK : E_FAIL);
            if (g_panel.acrylicBackdrop) {
                const auto r = g_panel.acrylicBackdrop->TestAppliedRecipe();
                winrt::check_hresult(r && std::fabs(r->luminosityOpacity - 0.82f) < 1e-4f &&
                    std::fabs(r->tintOpacity - 0.35f) < 1e-4f ? S_OK : E_FAIL);
            }
        }
        WindowProc(g_panel.window, kSetTheme, 2, 0);
        co_await NextNativeFrame();
        if (!contrast && !g_panel.rows.empty()) {
            winrt::check_hresult(g_panel.header.Background().as<Media::SolidColorBrush>().Color().A == 0 &&
                g_panel.rows[0].surface.Background().as<Media::SolidColorBrush>().Color().A == 255
                    ? S_OK : E_FAIL);
            if (g_panel.acrylicBackdrop) {
                const auto r = g_panel.acrylicBackdrop->TestAppliedRecipe();
                winrt::check_hresult(r && std::fabs(r->luminosityOpacity - 0.98f) < 1e-4f &&
                    std::fabs(r->tintOpacity - 0.575f) < 1e-4f ? S_OK : E_FAIL);
            }
        }

        // 启动透明实时预览（非激活窗口），校验 SetForceInputActive(true) 点亮玻璃且更新生效；结束后恢复 false。
        WindowProc(g_panel.window, kSetTheme, 1, 0);
        co_await NextNativeFrame();
        winrt::check_hresult(vpaste_winui_transparency_preview(true, 100, true));
        winrt::check_hresult(vpaste_winui_size_preview(true, false));
        co_await NextNativeFrame();
        winrt::check_hresult(IsWindowVisible(g_panel.window) != FALSE ? S_OK : E_FAIL);
        if (!contrast && g_panel.acrylicBackdrop) {
            winrt::check_hresult(g_panel.acrylicBackdrop->TestForceInputActive() &&
                g_panel.acrylicBackdrop->TestInputActive() ? S_OK : E_FAIL);
            const auto r = g_panel.acrylicBackdrop->TestAppliedRecipe();
            winrt::check_hresult(r && std::fabs(r->luminosityOpacity - 0.36f) < 1e-4f ? S_OK : E_FAIL);
        }
        winrt::check_hresult(vpaste_winui_size_preview(false, false));
        winrt::check_hresult(vpaste_winui_transparency_preview(false, 25, false));
        co_await NextNativeFrame();
        winrt::check_hresult(IsWindowVisible(g_panel.window) == FALSE ? S_OK : E_FAIL);
        if (g_panel.acrylicBackdrop) {
            winrt::check_hresult(!g_panel.acrylicBackdrop->TestForceInputActive() ? S_OK : E_FAIL);
            if (!contrast) {
                const auto r = g_panel.acrylicBackdrop->TestAppliedRecipe();
                winrt::check_hresult(r && std::fabs(r->luminosityOpacity - 0.82f) < 1e-4f ? S_OK : E_FAIL);
            }
        }

        // 5003: 验证 DEV 材质调参台手动覆盖优先与重置回落到设置页滑块配方。
        stage = 5003;
        winrt::check_hresult(vpaste_winui_set_transparency(80));
        co_await NextNativeFrame();
        ToggleMaterialTunerWindow();
        co_await NextNativeFrame();
        winrt::check_hresult(g_panel.acrylicTuner != nullptr && !g_panel.acrylicTuner->HasOverrideFor(false) ? S_OK : E_FAIL);
        winrt::check_hresult(ProfilesEqual(
            ActivePanelMaterialProfile(false),
            vpaste::winui::MaterialProfileForTransparency(80, false)) ? S_OK : E_FAIL);
        g_panel.acrylicTuner->ApplyPresetForTest(3);
        co_await NextNativeFrame();
        winrt::check_hresult(g_panel.acrylicTuner->HasOverrideFor(false) &&
            ActivePanelMaterialProfile(false).cardBorderStyle == vpaste::winui::CardBorderStyle::SoftGlass
                ? S_OK : E_FAIL);
        g_panel.acrylicTuner->ApplyPresetForTest(0);
        co_await NextNativeFrame();
        winrt::check_hresult(!g_panel.acrylicTuner->HasOverrideFor(false) &&
            ProfilesEqual(ActivePanelMaterialProfile(false), vpaste::winui::MaterialProfileForTransparency(80, false))
                ? S_OK : E_FAIL);
        g_panel.acrylicTuner->Hide();
        co_await NextNativeFrame();

        // 5004: 校验系统能力查询导出与高对比度强制 ResetToSystemDefault 回退。
        stage = 5004;
        bool hc = false;
        bool ts = false;
        winrt::check_hresult(vpaste_winui_get_transparency_capabilities(&hc, &ts));
        winrt::check_hresult(hc == contrast ? S_OK : E_FAIL);
        ApplyPanelMaterial(false, vpaste::winui::MaterialProfileForTransparency(100, false), true, true);
        if (g_panel.acrylicBackdrop) {
            winrt::check_hresult(!g_panel.acrylicBackdrop->TestAppliedRecipe().has_value() ? S_OK : E_FAIL);
        }
        winrt::check_hresult(g_panel.headerDivider.Visibility() == Visibility::Collapsed &&
            g_panel.headerHighlight.Visibility() == Visibility::Collapsed ? S_OK : E_FAIL);

        winrt::check_hresult(vpaste_winui_set_transparency(50));
        ApplyRowTheme();
        SetVisible(false, false, false);
        co_await NextNativeFrame();
        completion->set_value({S_OK, stage});
    } catch (winrt::hresult_error const &err) {
        std::fprintf(stderr, "WinUI transparency slider probe failed at stage %u: 0x%08X %s\n",
            stage, static_cast<unsigned>(err.code()), winrt::to_string(err.message()).c_str());
        completion->set_value({err.code(), stage});
    } catch (...) {
        completion->set_value({E_FAIL, stage});
    }
}

extern "C" __declspec(dllexport) int32_t vpaste_winui_test_transparency_slider(
    std::uint32_t *stage) noexcept {
    if (!stage || !g_dispatcher) return E_INVALIDARG;
    _CrtSetReportMode(_CRT_ASSERT, _CRTDBG_MODE_FILE);
    _CrtSetReportFile(_CRT_ASSERT, _CRTDBG_FILE_STDERR);
    auto completion = std::make_shared<std::promise<std::pair<HRESULT, std::uint32_t>>>();
    auto result = completion->get_future();
    if (!g_dispatcher.DispatcherQueue().TryEnqueue([completion] {
        RunTransparencySliderProbe(completion);
    })) return E_FAIL;
    if (result.wait_for(std::chrono::seconds(45)) != std::future_status::ready) {
        return HRESULT_FROM_WIN32(ERROR_TIMEOUT);
    }
    const auto [status, completedStage] = result.get();
    *stage = completedStage;
    return status;
}

winrt::fire_and_forget RunFocusActivationProbe(
    std::shared_ptr<std::promise<std::pair<HRESULT, std::uint32_t>>> completion) noexcept {
    using namespace winrt::Windows::Data::Json;
    std::uint32_t stage = 6001;
    std::vector<std::string> requests;
    PanelRequest savedRequest = nullptr;
    {
        std::lock_guard lock(g_stateMutex);
        savedRequest = g_request;
    }
    static std::vector<std::string> *focusProbeRequests = nullptr;
    focusProbeRequests = &requests;
    {
        std::lock_guard lock(g_stateMutex);
        g_request = [](const std::uint8_t *bytes, std::size_t length) {
            if (focusProbeRequests && bytes && length) {
                focusProbeRequests->emplace_back(reinterpret_cast<const char *>(bytes), length);
            }
        };
    }
    struct RestoreRequest {
        PanelRequest original;
        ~RestoreRequest() {
            std::lock_guard lock(g_stateMutex);
            g_request = original;
            focusProbeRequests = nullptr;
        }
    } restoreRequest{savedRequest};

    auto countPanelBlur = [&requests]() -> std::size_t {
        std::size_t count = 0;
        for (const auto &raw : requests) {
            const auto parsed = JsonObject::Parse(winrt::to_hstring(raw));
            if (parsed.GetNamedString(L"op", L"") == L"panelBlur") ++count;
        }
        return count;
    };

    try {
        // 6001: 纯逻辑校验物理 Alt 冲突保护与未激活态外部点击上升沿检测状态机。
        stage = 6001;
        winrt::check_hresult(vpaste::winui::SelectForegroundUnlockVirtualKey(false, false) == VK_LMENU ? S_OK : E_FAIL);
        winrt::check_hresult(vpaste::winui::SelectForegroundUnlockVirtualKey(true, false) == 0 ? S_OK : E_FAIL);
        winrt::check_hresult(vpaste::winui::SelectForegroundUnlockVirtualKey(false, true) == 0 ? S_OK : E_FAIL);
        winrt::check_hresult(vpaste::winui::SelectForegroundUnlockVirtualKey(true, true) == 0 ? S_OK : E_FAIL);
        {
            vpaste::winui::InactiveOutsideClickDetector detector;
            const RECT bounds{100, 600, 1080, 902};
            const POINT inside{300, 700};
            const POINT outside{300, 200};
            const vpaste::winui::InactiveOutsideClickGuard baseGuard{.visible = true, .foreground = false};

            // 呼出瞬间鼠标已按下不得误触发。
            detector.Reset(true);
            winrt::check_hresult(!detector.Observe({true}, outside, bounds, baseGuard) ? S_OK : E_FAIL);
            // 抬起后在面板内按下不得触发。
            winrt::check_hresult(!detector.Observe({false}, outside, bounds, baseGuard) ? S_OK : E_FAIL);
            winrt::check_hresult(!detector.Observe({true}, inside, bounds, baseGuard) ? S_OK : E_FAIL);
            // 抬起后在面板外按下（上升沿）应触发，持续按住不重复触发。
            winrt::check_hresult(!detector.Observe({false}, inside, bounds, baseGuard) ? S_OK : E_FAIL);
            winrt::check_hresult(detector.Observe({true}, outside, bounds, baseGuard) ? S_OK : E_FAIL);
            winrt::check_hresult(!detector.Observe({true}, outside, bounds, baseGuard) ? S_OK : E_FAIL);
            // 所有保护标志开启时均不得触发。
            for (const auto blocked : {
                vpaste::winui::InactiveOutsideClickGuard{.visible = false, .foreground = false},
                vpaste::winui::InactiveOutsideClickGuard{.visible = true, .foreground = true},
                vpaste::winui::InactiveOutsideClickGuard{.visible = true, .tagManagerViewActive = true},
                vpaste::winui::InactiveOutsideClickGuard{.visible = true, .hiddenForCardDrag = true},
                vpaste::winui::InactiveOutsideClickGuard{.visible = true, .sizePreviewActive = true},
                vpaste::winui::InactiveOutsideClickGuard{.visible = true, .deleteConfirmationOpen = true},
                vpaste::winui::InactiveOutsideClickGuard{.visible = true, .nativeEditorOpen = true},
            }) {
                detector.Reset(false);
                winrt::check_hresult(!detector.Observe({true}, outside, bounds, blocked) ? S_OK : E_FAIL);
                detector.Reset(false, g_panel.window);
                const vpaste::winui::InactivePanelInput change{false, true, GetDesktopWindow(), true};
                winrt::check_hresult(!detector.Observe(change, outside, bounds, blocked) ? S_OK : E_FAIL);
                winrt::check_hresult(!detector.Observe({false, false, change.foreground, true}, outside, bounds, baseGuard) ? S_OK : E_FAIL);
            }
        }

        // 6002: 真实 WinUI 主窗口未激活兜底定时器的启动、面板内/管理视图/拖拽屏蔽、面板外上升沿 panelBlur、
        //       WM_ACTIVATE(WA_ACTIVE) 立即停表，以及正常激活后 WM_ACTIVATE(WA_INACTIVE) 发 panelBlur。
        stage = 6002;
        SetVisible(true, true, false);
        const auto revealDeadline = std::chrono::steady_clock::now() + std::chrono::seconds(3);
        while ((!PanelVisible() || g_panel.dockRevealTimer) &&
               std::chrono::steady_clock::now() < revealDeadline) {
            co_await NextNativeFrame();
        }
        winrt::check_hresult(PanelVisible() && !g_panel.dockRevealTimer ? S_OK : E_FAIL);

        RECT bounds{};
        winrt::check_bool(GetWindowRect(g_panel.window, &bounds));
        const POINT insidePt{(bounds.left + bounds.right) / 2, (bounds.top + bounds.bottom) / 2};
        const POINT outsidePt{bounds.left - 24, bounds.top - 24};

        StartInactiveOutsideClickMonitor();
        winrt::check_hresult(g_inactiveOutsideClickTimerActive ? S_OK : E_FAIL);
        g_inactiveOutsideClickDetector.Reset(false);
        requests.clear();

        // 面板内点击不误发 panelBlur。
        winrt::check_hresult(!HandleInactiveOutsideClickObservation({true}, insidePt) ? S_OK : E_FAIL);
        winrt::check_hresult(!HandleInactiveOutsideClickObservation({false}, insidePt) ? S_OK : E_FAIL);
        winrt::check_hresult(countPanelBlur() == 0 ? S_OK : E_FAIL);

        // 管理视图激活期间不误发 panelBlur。
        g_panel.tagManagerViewActive = true;
        g_inactiveOutsideClickDetector.Reset(false);
        winrt::check_hresult(!HandleInactiveOutsideClickObservation({true}, outsidePt) ? S_OK : E_FAIL);
        winrt::check_hresult(countPanelBlur() == 0 ? S_OK : E_FAIL);
        g_panel.tagManagerViewActive = false;

        // 面板外上升沿发出 panelBlur（且按住期间不重复发）。
        g_inactiveOutsideClickDetector.Reset(false);
        winrt::check_hresult(HandleInactiveOutsideClickObservation({true}, outsidePt) ? S_OK : E_FAIL);
        winrt::check_hresult(countPanelBlur() == 1 ? S_OK : E_FAIL);
        winrt::check_hresult(!HandleInactiveOutsideClickObservation({true}, outsidePt) ? S_OK : E_FAIL);
        winrt::check_hresult(countPanelBlur() == 1 ? S_OK : E_FAIL);

        // 收到 WM_ACTIVATE(WA_ACTIVE) 后立即停表。
        WindowProc(g_panel.window, WM_ACTIVATE, WA_ACTIVE, 0);
        winrt::check_hresult(!g_inactiveOutsideClickTimerActive ? S_OK : E_FAIL);

        // 正常激活态收到 WM_ACTIVATE(WA_INACTIVE) 发出 panelBlur。
        requests.clear();
        WindowProc(g_panel.window, WM_ACTIVATE, WA_INACTIVE, 0);
        winrt::check_hresult(countPanelBlur() == 1 ? S_OK : E_FAIL);

        // 6003: 验证拖拽隐藏、CancelDockReveal 与 SetVisible(false) 均彻底清理未激活兜底定时器。
        stage = 6003;
        StartInactiveOutsideClickMonitor();
        winrt::check_hresult(g_inactiveOutsideClickTimerActive ? S_OK : E_FAIL);
        CancelDockReveal();
        winrt::check_hresult(!g_inactiveOutsideClickTimerActive ? S_OK : E_FAIL);

        StartInactiveOutsideClickMonitor();
        winrt::check_hresult(g_inactiveOutsideClickTimerActive ? S_OK : E_FAIL);
        g_hiddenForCardDrag = true;
        requests.clear();
        winrt::check_hresult(!HandleInactiveOutsideClickObservation({true}, outsidePt) ? S_OK : E_FAIL);
        winrt::check_hresult(!g_inactiveOutsideClickTimerActive && countPanelBlur() == 0 ? S_OK : E_FAIL);
        g_hiddenForCardDrag = false;

        StartInactiveOutsideClickMonitor();
        winrt::check_hresult(g_inactiveOutsideClickTimerActive ? S_OK : E_FAIL);
        SetVisible(false, false, false);
        co_await NextNativeFrame();
        winrt::check_hresult(!g_inactiveOutsideClickTimerActive && !PanelVisible() ? S_OK : E_FAIL);

        // An empty query still cancels a pending preview. A queued list-focus
        // request must not reactivate the panel after the user has switched away.
        stage = 6004;
        SetVisible(true, true, false);
        co_await NextNativeFrame();
        winrt::check_hresult(PanelVisible() ? S_OK : E_FAIL);
        RequestHistory();
        auto empty = JsonObject::Parse(LR"({"op":"query","data":{"items":[],"hasMore":false}})");
        empty.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(g_latestHistoryRequestId)));
        requests.clear();
        ApplyResponse(winrt::to_string(empty.Stringify()));
        winrt::check_hresult(g_panel.rows.empty() && g_panel.history.SelectedIndex() < 0 &&
            g_panel.emptyState.Visibility() == winrt::Microsoft::UI::Xaml::Visibility::Visible &&
            !requests.empty() && JsonObject::Parse(winrt::to_hstring(requests.back())).GetNamedString(L"op") == L"previewDismiss"
            ? S_OK : E_FAIL);
        {
            ActiveHistoryForTest activeHistory;
            WindowProc(g_panel.window, kFocusHistory, 0, 0);
        }
        winrt::check_hresult(winrt::Microsoft::UI::Xaml::Input::FocusManager::GetFocusedElement(g_panel.root.XamlRoot())
            ? S_OK : E_FAIL);
        requests.clear();
        WindowProc(g_panel.window, WM_ACTIVATE, WA_INACTIVE, 0);
        winrt::check_hresult(countPanelBlur() == 1 ? S_OK : E_FAIL);

        const auto other = CreateWindowExW(WS_EX_TOOLWINDOW, L"STATIC", L"Focus probe", WS_POPUP,
            0, 0, 16, 16, nullptr, nullptr, GetModuleHandleW(nullptr), nullptr);
        winrt::check_pointer(other);
        ShowWindow(other, SW_SHOW);
        SetForegroundWindow(other);
        SetFocus(other);
        StartInactiveOutsideClickMonitor();
        const auto previousForeground = GetForegroundWindow();
        const bool switched = previousForeground != g_panel.window && GetFocus() == other;
        WindowProc(g_panel.window, kFocusHistory, 0, 0);
        const bool stayedOutside = GetForegroundWindow() == previousForeground && GetFocus() == other && g_inactiveOutsideClickTimerActive;
        DestroyWindow(other);
        winrt::check_hresult(switched && stayedOutside ? S_OK : E_FAIL);

        // Simulate Alt+Tab without pointer movement, then a complete click between polls.
        stage = 6005;
        requests.clear();
        const auto desktop = GetDesktopWindow();
        g_inactiveOutsideClickDetector.Reset(false, desktop);
        const auto observe = HandleInactiveOutsideClickObservation;
        const auto internal = winrt::Microsoft::UI::GetWindowFromWindowId(g_panel.xamlSource.SiteBridge().WindowId());
        const vpaste::winui::InactivePanelInput external{false, false, desktop, true};
        winrt::check_hresult(!observe(external, insidePt) && !observe({}, insidePt) && !observe(external, insidePt) ? S_OK : E_FAIL);
        winrt::check_hresult(!observe({false, false, internal, false}, insidePt) ? S_OK : E_FAIL);
        winrt::check_hresult(!observe({}, insidePt) ? S_OK : E_FAIL);
        winrt::check_hresult(observe(external, insidePt) && !observe(external, insidePt) && countPanelBlur() == 1 ? S_OK : E_FAIL);
        const vpaste::winui::InactivePanelInput pulse{false, true, desktop, true};
        winrt::check_hresult(!observe(pulse, insidePt) && observe(pulse, outsidePt) &&
            !observe(external, outsidePt) && countPanelBlur() == 2 ? S_OK : E_FAIL);
        SetVisible(false, false, false);

        completion->set_value({S_OK, stage});
    } catch (winrt::hresult_error const &err) {
        std::fprintf(stderr, "WinUI focus activation probe failed at stage %u: 0x%08X %s\n",
            stage, static_cast<unsigned>(err.code()), winrt::to_string(err.message()).c_str());
        completion->set_value({err.code(), stage});
    } catch (...) {
        completion->set_value({E_FAIL, stage});
    }
}

extern "C" __declspec(dllexport) int32_t vpaste_winui_test_focus_activation(
    std::uint32_t *stage) noexcept {
    if (!stage || !g_dispatcher) return E_INVALIDARG;
    _CrtSetReportMode(_CRT_ASSERT, _CRTDBG_MODE_FILE);
    _CrtSetReportFile(_CRT_ASSERT, _CRTDBG_FILE_STDERR);
    auto completion = std::make_shared<std::promise<std::pair<HRESULT, std::uint32_t>>>();
    auto result = completion->get_future();
    if (!g_dispatcher.DispatcherQueue().TryEnqueue([completion] {
        RunFocusActivationProbe(completion);
    })) return E_FAIL;
    if (result.wait_for(std::chrono::seconds(45)) != std::future_status::ready) {
        return HRESULT_FROM_WIN32(ERROR_TIMEOUT);
    }
    const auto [status, completedStage] = result.get();
    *stage = completedStage;
    return status;
}

// ============================================================================
// Phase 3 前置门禁：WinUI 3 最小流式动图真机探针（Go/No-Go 4 项硬指标）
// ============================================================================
namespace {

constexpr std::uint64_t kGifProbeMaxSourceBytes = 10ull * 1024ull * 1024ull;

struct GifProbeBackgroundRead {
    std::vector<std::uint8_t> bytes;
    HRESULT hr = S_OK;
    DWORD lastError = 0;
    bool handleClosed = false;
};

// 在后台线程以共享删除权限打开文件、校验大小 <= 10 MiB、全量读入内存并立即关闭句柄。
GifProbeBackgroundRead ReadFileForGifProbeOnBackground(std::wstring const &path) {
    GifProbeBackgroundRead out{};
    HANDLE file = CreateFileW(
        path.c_str(),
        GENERIC_READ,
        FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
        nullptr,
        OPEN_EXISTING,
        FILE_ATTRIBUTE_NORMAL | FILE_FLAG_SEQUENTIAL_SCAN,
        nullptr);
    if (file == INVALID_HANDLE_VALUE) {
        out.lastError = GetLastError();
        out.hr = HRESULT_FROM_WIN32(out.lastError);
        return out;
    }

    auto closeNow = [&]() noexcept {
        if (file != INVALID_HANDLE_VALUE) {
            CloseHandle(file);
            file = INVALID_HANDLE_VALUE;
            out.handleClosed = true;
        }
    };

    LARGE_INTEGER fileSize{};
    if (!GetFileSizeEx(file, &fileSize)) {
        out.lastError = GetLastError();
        out.hr = HRESULT_FROM_WIN32(out.lastError);
        closeNow();
        return out;
    }
    if (fileSize.QuadPart <= 0 ||
        static_cast<std::uint64_t>(fileSize.QuadPart) > kGifProbeMaxSourceBytes) {
        out.hr = HRESULT_FROM_WIN32(ERROR_FILE_TOO_LARGE);
        closeNow();
        return out;
    }

    const auto totalBytes = static_cast<std::size_t>(fileSize.QuadPart);
    out.bytes.resize(totalBytes);
    std::size_t offset = 0;
    while (offset < totalBytes) {
        const auto chunk = static_cast<DWORD>(
            std::min<std::size_t>(totalBytes - offset, 1024u * 1024u));
        DWORD readNow = 0;
        if (!ReadFile(file, out.bytes.data() + offset, chunk, &readNow, nullptr)) {
            out.lastError = GetLastError();
            out.hr = HRESULT_FROM_WIN32(out.lastError);
            out.bytes.clear();
            closeNow();
            return out;
        }
        if (readNow == 0) {
            out.hr = HRESULT_FROM_WIN32(ERROR_HANDLE_EOF);
            out.bytes.clear();
            closeNow();
            return out;
        }
        offset += readNow;
    }

    // 读完立即关闭内核句柄，确保后续磁盘删除绝无共享冲突。
    closeNow();
    return out;
}

struct GifProbePixelStats {
    std::int32_t width = 0;
    std::int32_t height = 0;
    std::uint32_t leftRed = 0;
    std::uint32_t leftBlue = 0;
    std::uint32_t rightRed = 0;
    std::uint32_t rightBlue = 0;
};

struct GifProbeProcessSnapshot {
    std::uint64_t privateUsageBytes = 0;
    std::uint64_t workingSetBytes = 0;
    DWORD handles = 0;
    DWORD userObjects = 0;
    DWORD gdiObjects = 0;
    // 累计进程 CPU 时间（100ns 单位，kernel + user）与 DXGI 本地 GPU 内存使用（红线 12）。
    std::uint64_t cpuTime100ns = 0;
    std::uint64_t gpuLocalUsageBytes = 0;
    bool gpuQueryOk = false;
};

std::pair<std::uint64_t, bool> QueryGifProbeGpuLocalMemoryBytes() noexcept {
    winrt::com_ptr<IDXGIFactory4> factory;
    if (FAILED(CreateDXGIFactory1(IID_PPV_ARGS(factory.put()))) || !factory) {
        return {0, false};
    }
    winrt::com_ptr<IDXGIAdapter1> fallbackAdapter;
    for (UINT idx = 0;; ++idx) {
        winrt::com_ptr<IDXGIAdapter1> adapter;
        if (factory->EnumAdapters1(idx, adapter.put()) == DXGI_ERROR_NOT_FOUND) break;
        DXGI_ADAPTER_DESC1 desc{};
        if (FAILED(adapter->GetDesc1(&desc))) continue;
        if (!fallbackAdapter) fallbackAdapter = adapter;
        if ((desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE) != 0) continue;
        winrt::com_ptr<IDXGIAdapter3> adapter3;
        if (SUCCEEDED(adapter->QueryInterface(IID_PPV_ARGS(adapter3.put()))) && adapter3) {
            DXGI_QUERY_VIDEO_MEMORY_INFO info{};
            if (SUCCEEDED(adapter3->QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &info))) {
                return {info.CurrentUsage, true};
            }
        }
    }
    if (fallbackAdapter) {
        winrt::com_ptr<IDXGIAdapter3> adapter3;
        if (SUCCEEDED(fallbackAdapter->QueryInterface(IID_PPV_ARGS(adapter3.put()))) && adapter3) {
            DXGI_QUERY_VIDEO_MEMORY_INFO info{};
            if (SUCCEEDED(adapter3->QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &info))) {
                return {info.CurrentUsage, true};
            }
        }
    }
    return {0, false};
}

GifProbeProcessSnapshot CaptureGifProbeProcessSnapshot() {
    GifProbeProcessSnapshot snap{};
    PROCESS_MEMORY_COUNTERS_EX memory{};
    memory.cb = sizeof(memory);
    winrt::check_bool(GetProcessMemoryInfo(
        GetCurrentProcess(),
        reinterpret_cast<PROCESS_MEMORY_COUNTERS *>(&memory),
        sizeof(memory)));
    snap.privateUsageBytes = static_cast<std::uint64_t>(memory.PrivateUsage);
    snap.workingSetBytes = static_cast<std::uint64_t>(memory.WorkingSetSize);
    winrt::check_bool(GetProcessHandleCount(GetCurrentProcess(), &snap.handles));
    snap.userObjects = GetGuiResources(GetCurrentProcess(), GR_USEROBJECTS);
    snap.gdiObjects = GetGuiResources(GetCurrentProcess(), GR_GDIOBJECTS);
    FILETIME created{}, exited{}, kernel{}, user{};
    if (GetProcessTimes(GetCurrentProcess(), &created, &exited, &kernel, &user)) {
        ULARGE_INTEGER k{}, u{};
        k.LowPart = kernel.dwLowDateTime;
        k.HighPart = kernel.dwHighDateTime;
        u.LowPart = user.dwLowDateTime;
        u.HighPart = user.dwHighDateTime;
        snap.cpuTime100ns = k.QuadPart + u.QuadPart;
    }
    const auto [gpuBytes, gpuOk] = QueryGifProbeGpuLocalMemoryBytes();
    snap.gpuLocalUsageBytes = gpuBytes;
    snap.gpuQueryOk = gpuOk;
    return snap;
}

void PrintGifProbeProcessSnapshot(char const *label, GifProbeProcessSnapshot const &snap) {
    const double privateMiB = static_cast<double>(snap.privateUsageBytes) / (1024.0 * 1024.0);
    const double workingSetMiB = static_cast<double>(snap.workingSetBytes) / (1024.0 * 1024.0);
    const double cpuMs = static_cast<double>(snap.cpuTime100ns) / 10000.0;
    const double gpuLocalMiB = static_cast<double>(snap.gpuLocalUsageBytes) / (1024.0 * 1024.0);
    std::fprintf(
        stderr,
        "[GIF_PROBE][MEM] label=%s privateBytes=%llu (%.2f MiB) workingSetBytes=%llu (%.2f MiB) handles=%lu userObj=%lu gdiObj=%lu cpuMs=%.2f gpuLocalMiB=%.2f(ok=%d)\n",
        label,
        static_cast<unsigned long long>(snap.privateUsageBytes),
        privateMiB,
        static_cast<unsigned long long>(snap.workingSetBytes),
        workingSetMiB,
        static_cast<unsigned long>(snap.handles),
        static_cast<unsigned long>(snap.userObjects),
        static_cast<unsigned long>(snap.gdiObjects),
        cpuMs,
        gpuLocalMiB,
        snap.gpuQueryOk ? 1 : 0);
}

struct GifProbeLoadedBitmap {
    winrt::Microsoft::UI::Xaml::Media::Imaging::BitmapImage bitmap{nullptr};
    winrt::Windows::Storage::Streams::InMemoryRandomAccessStream stream{nullptr};
    winrt::event_token openedToken{};
    winrt::event_token failedToken{};
    bool openedFired = false;
    bool failedFired = false;
    bool setSourceCompleted = false;
    bool timedOut = false;
    std::int64_t loadMs = 0;
    std::shared_ptr<LONG> revokedFlag;
    std::shared_ptr<LONG> danglingCount;

    // 严格按裁决 ③.4 执行停播、撤销事件订阅与释放源，并返回是否出现悬空回调。
    void StopAndDetach(winrt::Microsoft::UI::Xaml::Controls::Image const &animatedImage,
                       winrt::Microsoft::UI::Xaml::Controls::Image const &staticPosterImage,
                       bool restoreStaticPoster) {
        if (bitmap) {
            try { bitmap.Stop(); } catch (...) {}
            if (revokedFlag) {
                InterlockedExchange(revokedFlag.get(), 1);
            }
            if (openedToken.value != 0) {
                bitmap.ImageOpened(openedToken);
                openedToken = {};
            }
            if (failedToken.value != 0) {
                bitmap.ImageFailed(failedToken);
                failedToken = {};
            }
        }
        if (animatedImage) {
            animatedImage.Visibility(winrt::Microsoft::UI::Xaml::Visibility::Collapsed);
            animatedImage.Source(nullptr);
        }
        if (restoreStaticPoster && staticPosterImage) {
            staticPosterImage.Visibility(winrt::Microsoft::UI::Xaml::Visibility::Visible);
        }
        bitmap = nullptr;
        if (stream) {
            try { stream.Close(); } catch (...) {}
            stream = nullptr;
        }
    }
};

// 通过 RenderTargetBitmap 抓取目标视觉元素的实际像素并统计左右半区红/蓝像素数。
winrt::Windows::Foundation::IAsyncAction SampleGifProbePixels(
    winrt::Microsoft::UI::Xaml::FrameworkElement element,
    std::shared_ptr<GifProbePixelStats> outStats) {
    using namespace winrt::Microsoft::UI::Xaml::Media::Imaging;
    using namespace winrt::Windows::Storage::Streams;
    element.UpdateLayout();
    RenderTargetBitmap rtb;
    co_await rtb.RenderAsync(element);
    const auto buffer = co_await rtb.GetPixelsAsync();
    std::vector<std::uint8_t> bytes(buffer.Length());
    DataReader::FromBuffer(buffer).ReadBytes(bytes);

    GifProbePixelStats stats{};
    stats.width = rtb.PixelWidth();
    stats.height = rtb.PixelHeight();
    if (stats.width <= 4 || stats.height <= 4) {
        *outStats = stats;
        co_return;
    }

    const std::int32_t midX = stats.width / 2;
    const std::int32_t margin = 2;
    for (std::int32_t y = margin; y < stats.height - margin; ++y) {
        for (std::int32_t x = margin; x < stats.width - margin; ++x) {
            // 避开中缝左右 2px 缩放过渡带，避免双线性采样干扰左右判定。
            if (x >= midX - margin && x < midX + margin) continue;
            const std::size_t idx = (static_cast<std::size_t>(y) * static_cast<std::size_t>(stats.width) +
                                     static_cast<std::size_t>(x)) * 4u;
            if (idx + 3 >= bytes.size()) continue;
            const std::uint8_t b = bytes[idx + 0];
            const std::uint8_t g = bytes[idx + 1];
            const std::uint8_t r = bytes[idx + 2];
            const bool isRed = (r >= 200 && g <= 50 && b <= 50);
            const bool isBlue = (b >= 200 && r <= 50 && g <= 50);
            if (x < midX) {
                if (isRed) ++stats.leftRed;
                if (isBlue) ++stats.leftBlue;
            } else {
                if (isRed) ++stats.rightRed;
                if (isBlue) ++stats.rightBlue;
            }
        }
    }
    *outStats = stats;
}

// 按裁决 ③.2~③.3：后台线程读盘并立即关柄 -> STA 写 InMemoryRandomAccessStream -> 配置 BitmapImage -> 先订阅再挂 Source 后 SetSourceAsync。
winrt::Windows::Foundation::IAsyncAction LoadStreamingBitmapForProbe(
    std::wstring filePath,
    winrt::Microsoft::UI::Xaml::Controls::Image targetImage,
    bool autoPlayFalse,
    std::shared_ptr<LONG> danglingCounter,
    std::shared_ptr<GifProbeLoadedBitmap> outLoaded) {
    using namespace winrt::Microsoft::UI::Xaml::Media::Imaging;
    using namespace winrt::Windows::Storage::Streams;

    const winrt::apartment_context ui;
    const auto startTime = std::chrono::steady_clock::now();

    // 1. 后台线程打开文件并读入内存后立刻 CloseHandle。
    co_await winrt::resume_background();
    auto readResult = ReadFileForGifProbeOnBackground(filePath);
    co_await ui;

    GifProbeLoadedBitmap loaded{};
    loaded.revokedFlag = std::make_shared<LONG>(0);
    loaded.danglingCount = danglingCounter;
    winrt::check_hresult(readResult.hr);
    winrt::check_hresult(readResult.handleClosed ? S_OK : E_FAIL);

    // 2. STA 线程写入 InMemoryRandomAccessStream（DataWriter -> StoreAsync -> DetachStream -> Seek(0)）。
    InMemoryRandomAccessStream stream;
    {
        DataWriter writer{stream};
        writer.WriteBytes(readResult.bytes);
        co_await writer.StoreAsync();
        writer.DetachStream();
        writer.Close();
    }
    stream.Seek(0);

    // 3. 配置 BitmapImage：AutoPlay(false)、IgnoreImageCache、绝不设 DecodePixelWidth/Height。
    BitmapImage bitmap;
    if (autoPlayFalse) {
        bitmap.AutoPlay(false);
    }
    bitmap.CreateOptions(BitmapCreateOptions::IgnoreImageCache);

    struct CallbackState {
        std::mutex mu;
        bool opened = false;
        bool failed = false;
        winrt::handle doneEvent{CreateEventW(nullptr, TRUE, FALSE, nullptr)};
    };
    auto cbState = std::make_shared<CallbackState>();
    winrt::check_bool(static_cast<bool>(cbState->doneEvent));

    auto revoked = loaded.revokedFlag;
    auto dangling = danglingCounter;
    loaded.openedToken = bitmap.ImageOpened(
        [cbState, revoked, dangling](auto const &, auto const &) {
            if (InterlockedCompareExchange(revoked.get(), 0, 0) != 0) {
                if (dangling) InterlockedIncrement(dangling.get());
                return;
            }
            {
                std::lock_guard lock(cbState->mu);
                cbState->opened = true;
            }
            SetEvent(cbState->doneEvent.get());
        });
    loaded.failedToken = bitmap.ImageFailed(
        [cbState, revoked, dangling](auto const &, auto const &) {
            if (InterlockedCompareExchange(revoked.get(), 0, 0) != 0) {
                if (dangling) InterlockedIncrement(dangling.get());
                return;
            }
            {
                std::lock_guard lock(cbState->mu);
                cbState->failed = true;
            }
            SetEvent(cbState->doneEvent.get());
        });

    // 4. 先挂 Source，再执行 SetSourceAsync(stream)。
    targetImage.Source(bitmap);
    co_await bitmap.SetSourceAsync(stream);
    loaded.setSourceCompleted = true;

    // 等待 ImageOpened / ImageFailed（兼容 SetSourceAsync 返回前或后触发两种次序，超时 2500ms）。
    const bool signaled = co_await winrt::resume_on_signal(
        cbState->doneEvent.get(), std::chrono::milliseconds(2500));
    co_await ui;
    {
        std::lock_guard lock(cbState->mu);
        loaded.openedFired = cbState->opened;
        loaded.failedFired = cbState->failed;
    }
    loaded.timedOut = !signaled && !loaded.openedFired && !loaded.failedFired;
    loaded.loadMs = std::chrono::duration_cast<std::chrono::milliseconds>(
        std::chrono::steady_clock::now() - startTime).count();
    loaded.bitmap = std::move(bitmap);
    loaded.stream = std::move(stream);
    *outLoaded = std::move(loaded);
}

winrt::fire_and_forget RunGifStreamingProbe(
    std::wstring fixtureDir,
    std::shared_ptr<std::promise<std::pair<HRESULT, std::uint32_t>>> completion) {
    using namespace winrt::Microsoft::UI::Xaml;
    using namespace winrt::Microsoft::UI::Xaml::Controls;
    using namespace winrt::Microsoft::UI::Xaml::Media;
    using namespace winrt::Microsoft::UI::Xaml::Media::Imaging;

    std::uint32_t stage = 7000;
    Border probeOverlay{nullptr};
    bool overlayAttached = false;

    auto cleanupOverlay = [&]() noexcept {
        try {
            if (overlayAttached && g_panel.dockHost && probeOverlay) {
                std::uint32_t idx = 0;
                if (g_panel.dockHost.Children().IndexOf(probeOverlay, idx)) {
                    g_panel.dockHost.Children().RemoveAt(idx);
                }
            }
            overlayAttached = false;
            probeOverlay = nullptr;
            SetVisible(false, false, false);
        } catch (...) {}
    };

    try {
        const winrt::apartment_context ui;
        const std::wstring sep = (!fixtureDir.empty() &&
                                  (fixtureDir.back() == L'\\' || fixtureDir.back() == L'/'))
                                     ? L""
                                     : L"\\";
        const std::wstring deleteTargetGif = fixtureDir + sep + L"delete_lock_target.gif";
        const std::wstring transparentTwoFrameGif = fixtureDir + sep + L"transparent_two_frame.gif";
        const std::wstring transparentPosterPng = fixtureDir + sep + L"transparent_poster_frame0.png";
        const std::wstring mediumGif = fixtureDir + sep + L"medium_320x240_20f.gif";
        const std::wstring smallGif = fixtureDir + sep + L"small_64x64_4f.gif";

        // 7001: 展示真实 WinUI 3 STA 窗口并挂载隔离双层探针 Grid { staticPosterImage, animatedImage }。
        stage = 7001;
        SetVisible(true, true, false);
        co_await AwaitDockRevealForTest();
        co_await NextNativeFrame();

        // 探针覆盖层：纯深灰中性底色 RGB(32,32,32)，确保透明区域与红/蓝像素完全可区分。
        probeOverlay = Border();
        probeOverlay.Width(160);
        probeOverlay.Height(160);
        probeOverlay.HorizontalAlignment(HorizontalAlignment::Center);
        probeOverlay.VerticalAlignment(VerticalAlignment::Center);
        probeOverlay.Background(SolidColorBrush{winrt::Windows::UI::Color{255, 32, 32, 32}});

        Grid dualLayerGrid;
        dualLayerGrid.Width(128);
        dualLayerGrid.Height(128);
        dualLayerGrid.HorizontalAlignment(HorizontalAlignment::Center);
        dualLayerGrid.VerticalAlignment(VerticalAlignment::Center);

        Image staticPosterImage;
        staticPosterImage.Stretch(Stretch::Uniform);
        staticPosterImage.Visibility(Visibility::Collapsed);

        Image animatedImage;
        animatedImage.Stretch(Stretch::Uniform);
        animatedImage.Visibility(Visibility::Collapsed);

        dualLayerGrid.Children().Append(staticPosterImage);
        dualLayerGrid.Children().Append(animatedImage);
        probeOverlay.Child(dualLayerGrid);
        g_panel.dockHost.Children().Append(probeOverlay);
        overlayAttached = true;

        probeOverlay.UpdateLayout();
        co_await NextNativeFrame();
        co_await NextNativeFrame();

        auto totalDangling = std::make_shared<LONG>(0);

        bool metric1Pass = false;
        bool metric2Pass = false;
        bool metric3Pass = false;
        bool metric4Pass = false;

        // ====================================================================
        // 指标 1：零磁盘文件锁（播放期间 DeleteFileW 实测）
        // ====================================================================
        stage = 7100;
        {
            std::fprintf(stderr, "\n[GIF_PROBE] === Metric 1: Zero File Lock (DeleteFileW during playback) ===\n");
            staticPosterImage.Visibility(Visibility::Collapsed);
            animatedImage.Visibility(Visibility::Visible);
            auto loadedPtr = std::make_shared<GifProbeLoadedBitmap>();
            co_await LoadStreamingBitmapForProbe(
                deleteTargetGif, animatedImage, true, totalDangling, loadedPtr);
            auto &loaded = *loadedPtr;

            const bool isAnimated = loaded.bitmap && loaded.bitmap.IsAnimatedBitmap();
            if (loaded.bitmap && loaded.openedFired && isAnimated) {
                loaded.bitmap.Play();
            }
            co_await NextNativeFrame();
            co_await winrt::resume_after(std::chrono::milliseconds(50));
            co_await ui;
            co_await NextNativeFrame();

            const bool isPlayingBeforeDelete = loaded.bitmap && loaded.bitmap.IsPlaying();

            // 播放期间直接删除源文件，实测是否存在共享冲突。
            SetLastError(0);
            const BOOL deleteOk = DeleteFileW(deleteTargetGif.c_str());
            const DWORD deleteErr = deleteOk ? 0 : GetLastError();
            SetLastError(0);
            const DWORD attrAfterDelete = GetFileAttributesW(deleteTargetGif.c_str());
            const DWORD attrErr = GetLastError();

            // 删除后继续推进播放 240ms，验证内存流动画继续运行不崩溃。
            co_await winrt::resume_after(std::chrono::milliseconds(240));
            co_await ui;
            co_await NextNativeFrame();
            const bool isPlayingAfterDelete = loaded.bitmap && loaded.bitmap.IsPlaying();
            auto afterDeleteStatsPtr = std::make_shared<GifProbePixelStats>();
            co_await SampleGifProbePixels(dualLayerGrid, afterDeleteStatsPtr);
            const auto &afterDeleteStats = *afterDeleteStatsPtr;

            metric1Pass = loaded.openedFired && !loaded.failedFired && !loaded.timedOut &&
                          isAnimated && isPlayingBeforeDelete &&
                          (deleteOk != 0) && (deleteErr == 0) &&
                          (attrAfterDelete == INVALID_FILE_ATTRIBUTES) &&
                          isPlayingAfterDelete &&
                          (afterDeleteStats.leftRed > 0 || afterDeleteStats.rightBlue > 0);

            std::fprintf(
                stderr,
                "[GIF_PROBE][M1] pass=%d opened=%d failed=%d timedOut=%d loadMs=%lld isAnimated=%d isPlayingBefore=%d deleteOk=%d deleteErr=%lu attrAfter=0x%08lX attrErr=%lu isPlayingAfter=%d pixels=%dx%d(LRed=%u,RBlue=%u)\n",
                metric1Pass ? 1 : 0,
                loaded.openedFired ? 1 : 0,
                loaded.failedFired ? 1 : 0,
                loaded.timedOut ? 1 : 0,
                static_cast<long long>(loaded.loadMs),
                isAnimated ? 1 : 0,
                isPlayingBeforeDelete ? 1 : 0,
                deleteOk ? 1 : 0,
                static_cast<unsigned long>(deleteErr),
                static_cast<unsigned long>(attrAfterDelete),
                static_cast<unsigned long>(attrErr),
                isPlayingAfterDelete ? 1 : 0,
                afterDeleteStats.width,
                afterDeleteStats.height,
                afterDeleteStats.leftRed,
                afterDeleteStats.rightBlue);

            loaded.StopAndDetach(animatedImage, staticPosterImage, false);
            co_await NextNativeFrame();
        }

        // ====================================================================
        // 指标 2：AutoPlay=false 绝不偷跑
        // ====================================================================
        stage = 7200;
        {
            std::fprintf(stderr, "\n[GIF_PROBE] === Metric 2: AutoPlay=false Must Never Auto-Start ===\n");
            staticPosterImage.Visibility(Visibility::Collapsed);
            animatedImage.Visibility(Visibility::Visible);
            auto loadedPtr = std::make_shared<GifProbeLoadedBitmap>();
            co_await LoadStreamingBitmapForProbe(
                transparentTwoFrameGif, animatedImage, true, totalDangling, loadedPtr);
            auto &loaded = *loadedPtr;

            co_await NextNativeFrame();
            const bool isAnimatedT0 = loaded.bitmap && loaded.bitmap.IsAnimatedBitmap();
            const bool isPlayingT0 = loaded.bitmap && loaded.bitmap.IsPlaying();
            auto statsT0Ptr = std::make_shared<GifProbePixelStats>();
            co_await SampleGifProbePixels(dualLayerGrid, statsT0Ptr);
            const auto &statsT0 = *statsT0Ptr;

            // 不调用 Play()，推进 240ms + 多个 UI 帧（远超单帧 120ms 延迟），验证绝不偷跑。
            for (int step = 0; step < 6; ++step) {
                co_await winrt::resume_after(std::chrono::milliseconds(40));
                co_await ui;
                co_await NextNativeFrame();
            }

            const bool isAnimatedT1 = loaded.bitmap && loaded.bitmap.IsAnimatedBitmap();
            const bool isPlayingT1 = loaded.bitmap && loaded.bitmap.IsPlaying();
            auto statsT1Ptr = std::make_shared<GifProbePixelStats>();
            co_await SampleGifProbePixels(dualLayerGrid, statsT1Ptr);
            const auto &statsT1 = *statsT1Ptr;

            metric2Pass = loaded.openedFired && !loaded.failedFired && !loaded.timedOut &&
                          isAnimatedT0 && !isPlayingT0 &&
                          isAnimatedT1 && !isPlayingT1 &&
                          statsT0.leftRed > 0 && statsT0.rightBlue == 0 &&
                          statsT1.leftRed > 0 && statsT1.rightBlue == 0;

            std::fprintf(
                stderr,
                "[GIF_PROBE][M2] pass=%d opened=%d failed=%d timedOut=%d loadMs=%lld T0(anim=%d,play=%d,LRed=%u,RBlue=%u) T1_240ms(anim=%d,play=%d,LRed=%u,RBlue=%u)\n",
                metric2Pass ? 1 : 0,
                loaded.openedFired ? 1 : 0,
                loaded.failedFired ? 1 : 0,
                loaded.timedOut ? 1 : 0,
                static_cast<long long>(loaded.loadMs),
                isAnimatedT0 ? 1 : 0,
                isPlayingT0 ? 1 : 0,
                statsT0.leftRed,
                statsT0.rightBlue,
                isAnimatedT1 ? 1 : 0,
                isPlayingT1 ? 1 : 0,
                statsT1.leftRed,
                statsT1.rightBlue);

            loaded.StopAndDetach(animatedImage, staticPosterImage, false);
            co_await NextNativeFrame();
        }

        // ====================================================================
        // 指标 3：透明多帧跨帧像素变化、无第 0 帧透印及停播还原
        // ====================================================================
        stage = 7300;
        {
            std::fprintf(stderr, "\n[GIF_PROBE] === Metric 3: Transparent Multi-Frame, Zero Frame0 Bleed-Through & Stop Restore ===\n");
            // 3.1 底层 staticPosterImage 挂第 0 帧静态 PNG 海报。
            staticPosterImage.Visibility(Visibility::Visible);
            animatedImage.Visibility(Visibility::Collapsed);
            auto posterLoadedPtr = std::make_shared<GifProbeLoadedBitmap>();
            co_await LoadStreamingBitmapForProbe(
                transparentPosterPng, staticPosterImage, false, totalDangling, posterLoadedPtr);
            auto &posterLoaded = *posterLoadedPtr;
            co_await NextNativeFrame();
            auto posterStatsPtr = std::make_shared<GifProbePixelStats>();
            co_await SampleGifProbePixels(dualLayerGrid, posterStatsPtr);
            const auto &posterStats = *posterStatsPtr;
            std::fprintf(
                stderr,
                "[GIF_PROBE][M3] poster opened=%d failed=%d timedOut=%d pixels=%dx%d(LRed=%u,LBlue=%u,RRed=%u,RBlue=%u)\n",
                posterLoaded.openedFired ? 1 : 0,
                posterLoaded.failedFired ? 1 : 0,
                posterLoaded.timedOut ? 1 : 0,
                posterStats.width,
                posterStats.height,
                posterStats.leftRed,
                posterStats.leftBlue,
                posterStats.rightRed,
                posterStats.rightBlue);

            // 3.2 上层 animatedImage 在 Collapsed 态先走流式加载（真实还原裁决 ③.3 场景），观测 ImageOpened 是否按期触发。
            auto animLoadedPtr = std::make_shared<GifProbeLoadedBitmap>();
            co_await LoadStreamingBitmapForProbe(
                transparentTwoFrameGif, animatedImage, true, totalDangling, animLoadedPtr);
            auto &animLoaded = *animLoadedPtr;
            const bool openedWhileCollapsed = animLoaded.openedFired;
            std::fprintf(
                stderr,
                "[GIF_PROBE][M3] anim load while animatedImage=Collapsed: setSource=%d opened=%d failed=%d timedOut=%d loadMs=%lld isAnim=%d\n",
                animLoaded.setSourceCompleted ? 1 : 0,
                animLoaded.openedFired ? 1 : 0,
                animLoaded.failedFired ? 1 : 0,
                animLoaded.timedOut ? 1 : 0,
                static_cast<long long>(animLoaded.loadMs),
                (animLoaded.bitmap && animLoaded.bitmap.IsAnimatedBitmap()) ? 1 : 0);

            // 3.3 若 Collapsed 下未触发 ImageOpened，记录真实行为并验证 Visible 后是否打开（绝不隐瞒，用于客观决策）。
            bool openedOnlyAfterVisible = false;
            if (!animLoaded.openedFired && !animLoaded.failedFired && animLoaded.bitmap) {
                animatedImage.Visibility(Visibility::Visible);
                co_await NextNativeFrame();
                co_await winrt::resume_after(std::chrono::milliseconds(150));
                co_await ui;
                co_await NextNativeFrame();
                openedOnlyAfterVisible = animLoaded.bitmap.PixelWidth() > 0 && animLoaded.bitmap.IsAnimatedBitmap();
                std::fprintf(
                    stderr,
                    "[GIF_PROBE][M3] fallback after making Visible: pixelW=%d isAnim=%d\n",
                    animLoaded.bitmap.PixelWidth(),
                    animLoaded.bitmap.IsAnimatedBitmap() ? 1 : 0);
            }

            // 3.4 严格按裁决 ③.4 执行：animatedImage.Visibility(Visible) -> bitmap.Play() -> 隐藏底层 staticPosterImage(Collapsed)。
            const bool isAnimated = animLoaded.bitmap && animLoaded.bitmap.IsAnimatedBitmap();
            animatedImage.Visibility(Visibility::Visible);
            if (animLoaded.bitmap) {
                animLoaded.bitmap.Play();
            }
            staticPosterImage.Visibility(Visibility::Collapsed);
            co_await NextNativeFrame();

            bool sawFrame0 = false;
            bool sawFrame1Clean = false;
            bool sawFrame1BleedThrough = false;
            GifProbePixelStats frame0Sample{};
            GifProbePixelStats frame1Sample{};
            std::int64_t frame0AtMs = -1;
            std::int64_t frame1AtMs = -1;

            const auto playStart = std::chrono::steady_clock::now();
            for (int poll = 0; poll < 40; ++poll) {
                const auto elapsedMs = std::chrono::duration_cast<std::chrono::milliseconds>(
                    std::chrono::steady_clock::now() - playStart).count();
                auto samplePtr = std::make_shared<GifProbePixelStats>();
                co_await SampleGifProbePixels(dualLayerGrid, samplePtr);
                const auto &sample = *samplePtr;
                if (poll < 12 || (!sawFrame0 && sample.leftRed > 0 && sample.rightBlue == 0) ||
                    (!sawFrame1Clean && sample.rightBlue > 0)) {
                    std::fprintf(
                        stderr,
                        "[GIF_PROBE][M3] poll=%02d t=%lldms isPlaying=%d LRed=%u LBlue=%u RRed=%u RBlue=%u\n",
                        poll,
                        static_cast<long long>(elapsedMs),
                        (animLoaded.bitmap && animLoaded.bitmap.IsPlaying()) ? 1 : 0,
                        sample.leftRed,
                        sample.leftBlue,
                        sample.rightRed,
                        sample.rightBlue);
                }
                if (!sawFrame0 && sample.leftRed > 0 && sample.rightBlue == 0) {
                    sawFrame0 = true;
                    frame0Sample = sample;
                    frame0AtMs = elapsedMs;
                }
                if (sample.rightBlue > 0) {
                    if (sample.leftRed > 0) {
                        sawFrame1BleedThrough = true;
                    } else if (!sawFrame1Clean) {
                        sawFrame1Clean = true;
                        frame1Sample = sample;
                        frame1AtMs = elapsedMs;
                    }
                }
                if (sawFrame0 && sawFrame1Clean && poll >= 8) {
                    break;
                }
                co_await winrt::resume_after(std::chrono::milliseconds(30));
                co_await ui;
                co_await NextNativeFrame();
            }

            // 3.5 执行停播流程：Stop() -> 撤订阅 -> animatedImage(Collapsed) -> Source(nullptr) -> 恢复 staticPosterImage(Visible)。
            const auto bitmapBeforeDetach = animLoaded.bitmap;
            animLoaded.StopAndDetach(animatedImage, staticPosterImage, true);
            co_await NextNativeFrame();
            co_await NextNativeFrame();
            const bool isPlayingAfterStop = bitmapBeforeDetach && bitmapBeforeDetach.IsPlaying();
            auto restoredStatsPtr = std::make_shared<GifProbePixelStats>();
            co_await SampleGifProbePixels(dualLayerGrid, restoredStatsPtr);
            const auto &restoredStats = *restoredStatsPtr;

            metric3Pass = posterLoaded.openedFired &&
                          posterStats.leftRed > 0 && posterStats.rightBlue == 0 &&
                          openedWhileCollapsed && isAnimated &&
                          sawFrame0 && sawFrame1Clean && !sawFrame1BleedThrough &&
                          !isPlayingAfterStop &&
                          restoredStats.leftRed > 0 && restoredStats.rightBlue == 0;

            std::fprintf(
                stderr,
                "[GIF_PROBE][M3] pass=%d openedWhileCollapsed=%d openedOnlyAfterVisible=%d sawFrame0=%d(t=%lldms,LRed=%u,RBlue=%u) sawFrame1Clean=%d(t=%lldms,LRed=%u,RBlue=%u) bleedThrough=%d isPlayingAfterStop=%d restored(LRed=%u,RBlue=%u)\n",
                metric3Pass ? 1 : 0,
                openedWhileCollapsed ? 1 : 0,
                openedOnlyAfterVisible ? 1 : 0,
                sawFrame0 ? 1 : 0,
                static_cast<long long>(frame0AtMs),
                frame0Sample.leftRed,
                frame0Sample.rightBlue,
                sawFrame1Clean ? 1 : 0,
                static_cast<long long>(frame1AtMs),
                frame1Sample.leftRed,
                frame1Sample.rightBlue,
                sawFrame1BleedThrough ? 1 : 0,
                isPlayingAfterStop ? 1 : 0,
                restoredStats.leftRed,
                restoredStats.rightBlue);

            // 清理静态海报，准备进入指标 4。
            posterLoaded.StopAndDetach(staticPosterImage, nullptr, false);
            co_await NextNativeFrame();
        }

        // ====================================================================
        // 指标 4：100 次切卡/播停释放循环无单调内存/句柄泄漏
        // ====================================================================
        stage = 7400;
        {
            std::fprintf(stderr, "\n[GIF_PROBE] === Metric 4: 100-Cycle Switch/Play/Stop Release Stability ===\n");
            // 挂载静态底图模拟真实双层切换循环。
            staticPosterImage.Visibility(Visibility::Visible);
            auto posterLoadedPtr = std::make_shared<GifProbeLoadedBitmap>();
            co_await LoadStreamingBitmapForProbe(
                transparentPosterPng, staticPosterImage, false, totalDangling, posterLoadedPtr);
            auto &posterLoaded = *posterLoadedPtr;
            co_await NextNativeFrame();

            const auto snap0 = CaptureGifProbeProcessSnapshot();
            PrintGifProbeProcessSnapshot("iter_000_before_warmup", snap0);

            GifProbeProcessSnapshot snap10{};
            GifProbeProcessSnapshot snap50{};
            GifProbeProcessSnapshot snap100{};

            std::uint32_t cycleFailures = 0;
            const auto loopStart = std::chrono::steady_clock::now();

            for (int iter = 1; iter <= 100; ++iter) {
                const std::wstring &targetPath = (iter % 2 == 0) ? mediumGif : smallGif;
                auto loadedPtr = std::make_shared<GifProbeLoadedBitmap>();
                co_await LoadStreamingBitmapForProbe(
                    targetPath, animatedImage, true, totalDangling, loadedPtr);
                auto &loaded = *loadedPtr;

                const bool ok = loaded.openedFired && !loaded.failedFired && !loaded.timedOut &&
                                loaded.bitmap && loaded.bitmap.IsAnimatedBitmap();
                if (!ok) {
                    ++cycleFailures;
                    std::fprintf(
                        stderr,
                        "[GIF_PROBE][M4] iter=%d FAILED opened=%d failed=%d timedOut=%d\n",
                        iter,
                        loaded.openedFired ? 1 : 0,
                        loaded.failedFired ? 1 : 0,
                        loaded.timedOut ? 1 : 0);
                } else {
                    animatedImage.Visibility(Visibility::Visible);
                    loaded.bitmap.Play();
                    staticPosterImage.Visibility(Visibility::Collapsed);
                    co_await NextNativeFrame();
                    co_await winrt::resume_after(std::chrono::milliseconds(16));
                    co_await ui;
                    co_await NextNativeFrame();
                }

                loaded.StopAndDetach(animatedImage, staticPosterImage, true);
                co_await NextNativeFrame();

                // 每 10 轮纳入真实面板显隐（Hide/Show）循环，贴合红线 12 真机切换路径。
                if (iter % 10 == 0) {
                    SetVisible(false, false, false);
                    co_await NextNativeFrame();
                    SetVisible(true, true, false);
                    co_await AwaitDockRevealForTest();
                    co_await NextNativeFrame();
                }

                if (iter == 10) {
                    snap10 = CaptureGifProbeProcessSnapshot();
                    PrintGifProbeProcessSnapshot("iter_010_baseline", snap10);
                } else if (iter == 50) {
                    snap50 = CaptureGifProbeProcessSnapshot();
                    PrintGifProbeProcessSnapshot("iter_050_mid", snap50);
                } else if (iter == 100) {
                    snap100 = CaptureGifProbeProcessSnapshot();
                    PrintGifProbeProcessSnapshot("iter_100_end", snap100);
                }
            }

            // 静置 300ms 观测延迟回收稳定态，随后再静置 1000ms 实测停播静置期 CPU 与 GPU 显存趋势。
            co_await winrt::resume_after(std::chrono::milliseconds(300));
            co_await ui;
            co_await NextNativeFrame();
            const auto snapSettled = CaptureGifProbeProcessSnapshot();
            PrintGifProbeProcessSnapshot("iter_100_settled_300ms", snapSettled);

            co_await winrt::resume_after(std::chrono::milliseconds(1000));
            co_await ui;
            const auto snapIdleAfter1s = CaptureGifProbeProcessSnapshot();
            PrintGifProbeProcessSnapshot("iter_100_idle_1300ms", snapIdleAfter1s);

            const auto totalLoopMs = std::chrono::duration_cast<std::chrono::milliseconds>(
                std::chrono::steady_clock::now() - loopStart).count();
            const std::int64_t handleDelta10To50 =
                static_cast<std::int64_t>(snap50.handles) - static_cast<std::int64_t>(snap10.handles);
            const std::int64_t handleDelta10To100 =
                static_cast<std::int64_t>(snap100.handles) - static_cast<std::int64_t>(snap10.handles);
            const std::int64_t handleDelta10ToSettled =
                static_cast<std::int64_t>(snapSettled.handles) - static_cast<std::int64_t>(snap10.handles);
            const double memDelta10To50MiB =
                (static_cast<double>(snap50.privateUsageBytes) - static_cast<double>(snap10.privateUsageBytes)) /
                (1024.0 * 1024.0);
            const double memDelta10To100MiB =
                (static_cast<double>(snap100.privateUsageBytes) - static_cast<double>(snap10.privateUsageBytes)) /
                (1024.0 * 1024.0);
            const double memDelta10ToSettledMiB =
                (static_cast<double>(snapSettled.privateUsageBytes) - static_cast<double>(snap10.privateUsageBytes)) /
                (1024.0 * 1024.0);
            const double wsDelta10ToSettledMiB =
                (static_cast<double>(snapSettled.workingSetBytes) - static_cast<double>(snap10.workingSetBytes)) /
                (1024.0 * 1024.0);
            const double gpuDelta10To50MiB =
                (static_cast<double>(snap50.gpuLocalUsageBytes) - static_cast<double>(snap10.gpuLocalUsageBytes)) /
                (1024.0 * 1024.0);
            const double gpuDelta10To100MiB =
                (static_cast<double>(snap100.gpuLocalUsageBytes) - static_cast<double>(snap10.gpuLocalUsageBytes)) /
                (1024.0 * 1024.0);
            const double gpuDelta10ToSettledMiB =
                (static_cast<double>(snapSettled.gpuLocalUsageBytes) - static_cast<double>(snap10.gpuLocalUsageBytes)) /
                (1024.0 * 1024.0);
            const double idleCpuDeltaMs =
                static_cast<double>(snapIdleAfter1s.cpuTime100ns >= snapSettled.cpuTime100ns
                    ? (snapIdleAfter1s.cpuTime100ns - snapSettled.cpuTime100ns) : 0) / 10000.0;
            const LONG danglingNow = InterlockedCompareExchange(totalDangling.get(), 0, 0);

            // 判定标准：0 失败、0 悬空回调、句柄净增 <= 20，私有内存净增 < 32 MiB，
            // GPU 显存无单调暴涨（< 64 MiB）且停播静置 1s 内 CPU 增量近零（<= 100ms）。
            metric4Pass = (cycleFailures == 0) && (danglingNow == 0) &&
                          (handleDelta10To100 <= 20) && (handleDelta10ToSettled <= 20) &&
                          (memDelta10To100MiB < 32.0) && (memDelta10ToSettledMiB < 32.0) &&
                          (!snapSettled.gpuQueryOk || gpuDelta10ToSettledMiB < 64.0) &&
                          (idleCpuDeltaMs <= 100.0);

            std::fprintf(
                stderr,
                "[GIF_PROBE][M4] pass=%d totalLoopMs=%lld panelShowHideCycles=10 failures=%u danglingCallbacks=%ld handleDelta(10->50=%lld, 10->100=%lld, 10->settled=%lld) privateMemDeltaMiB(10->50=%.2f, 10->100=%.2f, 10->settled=%.2f) workingSetDeltaMiB(10->settled=%.2f) gpuLocalDeltaMiB(10->50=%.2f, 10->100=%.2f, 10->settled=%.2f, ok=%d) idleCpu1sMs=%.2f\n",
                metric4Pass ? 1 : 0,
                static_cast<long long>(totalLoopMs),
                cycleFailures,
                danglingNow,
                static_cast<long long>(handleDelta10To50),
                static_cast<long long>(handleDelta10To100),
                static_cast<long long>(handleDelta10ToSettled),
                memDelta10To50MiB,
                memDelta10To100MiB,
                memDelta10ToSettledMiB,
                wsDelta10ToSettledMiB,
                gpuDelta10To50MiB,
                gpuDelta10To100MiB,
                gpuDelta10ToSettledMiB,
                snapSettled.gpuQueryOk ? 1 : 0,
                idleCpuDeltaMs);

            posterLoaded.StopAndDetach(staticPosterImage, nullptr, false);
            co_await NextNativeFrame();
        }

        stage = 7500;
        const bool allPassed = metric1Pass && metric2Pass && metric3Pass && metric4Pass;
        std::fprintf(
            stderr,
            "\n[GIF_PROBE][SUMMARY] verdict=%s M1=%d M2=%d M3=%d M4=%d danglingTotal=%ld\n",
            allPassed ? "GO" : "NO_GO",
            metric1Pass ? 1 : 0,
            metric2Pass ? 1 : 0,
            metric3Pass ? 1 : 0,
            metric4Pass ? 1 : 0,
            InterlockedCompareExchange(totalDangling.get(), 0, 0));

        cleanupOverlay();
        completion->set_value({allPassed ? S_OK : E_FAIL, stage});
    } catch (winrt::hresult_error const &err) {
        std::fprintf(stderr, "WinUI GIF streaming probe failed at stage %u: 0x%08X %s\n",
            stage, static_cast<unsigned>(err.code()), winrt::to_string(err.message()).c_str());
        cleanupOverlay();
        completion->set_value({err.code(), stage});
    } catch (...) {
        std::fprintf(stderr, "WinUI GIF streaming probe failed with unknown exception at stage %u\n", stage);
        cleanupOverlay();
        completion->set_value({E_FAIL, stage});
    }
}

} // namespace

extern "C" __declspec(dllexport) int32_t vpaste_winui_test_gif_streaming_probe(
    const wchar_t *fixtureDir,
    std::uint32_t *stage) noexcept {
    if (!fixtureDir || !*fixtureDir || !stage || !g_dispatcher) return E_INVALIDARG;
    _CrtSetReportMode(_CRT_ASSERT, _CRTDBG_MODE_FILE);
    _CrtSetReportFile(_CRT_ASSERT, _CRTDBG_FILE_STDERR);
    auto completion = std::make_shared<std::promise<std::pair<HRESULT, std::uint32_t>>>();
    auto result = completion->get_future();
    std::wstring dir{fixtureDir};
    if (!g_dispatcher.DispatcherQueue().TryEnqueue([dir = std::move(dir), completion]() mutable {
        RunGifStreamingProbe(std::move(dir), completion);
    })) return E_FAIL;
    if (result.wait_for(std::chrono::seconds(120)) != std::future_status::ready) {
        return HRESULT_FROM_WIN32(ERROR_TIMEOUT);
    }
    const auto [status, completedStage] = result.get();
    *stage = completedStage;
    return status;
}
