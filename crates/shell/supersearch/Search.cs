using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;
using System.Threading.Tasks;
using System.Web.Script.Serialization;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Interop;
using System.Windows.Markup;
using System.Windows.Media;
using System.Windows.Media.Animation;
using System.Windows.Threading;

namespace SmoothSearch
{
    internal sealed class Row
    {
        internal bool Folder;
        public string Full { get; private set; }
        public string Parent { get; private set; }
        public string Name { get; private set; }
        public string Mark { get; private set; }
        public Brush Color { get; private set; }
        public Brush Tint { get; private set; }
        public string Side { get { return Files.Pinned(Full) ? "已置顶" : ""; } }

        internal static Brush Paint(string hex)
        {
            var b = new SolidColorBrush((System.Windows.Media.Color)ColorConverter.ConvertFromString(hex));
            b.Freeze();
            return b;
        }
        internal Row(string file, bool folder)
        {
            Full = file;
            Folder = folder;
            Name = Path.GetFileName(file);
            if (String.IsNullOrWhiteSpace(Name)) Name = file;
            Parent = Path.GetDirectoryName(file);
            string ext = Path.GetExtension(file).TrimStart('.').ToUpperInvariant();
            string color = "AABFDC";
            Mark = ext.Length > 0 && ext.Length <= 4 ? ext : "FILE";
            if (folder) { Mark = "DIR"; color = "F3C771"; }
            else if (ext.StartsWith("XL") || ext == "CSV") { Mark = "XLS"; color = "61E4B0"; }
            else if (ext.StartsWith("DOC") || ext == "RTF") { Mark = "DOC"; color = "88BBFF"; }
            else if (ext == "PDF") color = "FF928D";
            else if (ext.StartsWith("PPT")) { Mark = "PPT"; color = "FFAF81"; }
            else if (" JPG JPEG PNG GIF WEBP TIF TIFF BMP HEIC ".Contains(" " + ext + " ")) { Mark = "IMG"; color = "C5A6FF"; }
            Color = Paint("#" + color); Tint = Paint("#20" + color);
        }
    }

    internal sealed class SearchWindow : Window
    {
        [DllImport("dwmapi.dll")] static extern int DwmSetWindowAttribute(IntPtr h, int id, ref int value, int size);
        [DllImport("user32.dll")] static extern bool SetForegroundWindow(IntPtr h);

        readonly Grid view;
        readonly TextBox query;
        readonly ListBox results;
        readonly ContentControl viewer;
        readonly DispatcherTimer typing = Timer(170), selection = Timer(130), restore = Timer(1800);
        readonly JavaScriptSerializer json = new JavaScriptSerializer { MaxJsonLength = 8388608 };
        readonly List<Button> tabs = new List<Button>();
        readonly string[] sorts = { "相关度", "最新修改", "文件最大", "名称 A–Z" };
        readonly StreamWriter output;
        int category, sort, seq, previewId, page, pages, limit = 100;
        bool zoom, dragging, ready, inFlight, queued, reset;
        string status = "";
        string shortcut = "Ctrl+F", choice = "";
        bool pendingKey;
        bool Editing { get { return Get<Border>("Editor").Visibility == Visibility.Visible; } }
        Point start;
        Row pressed;
        Row Current { get { return results.SelectedItem as Row; } }
        T Get<T>(string name) where T : FrameworkElement { return (T)view.FindName(name); }
        Button Btn(string name) { return Get<Button>(name); }
        TextBlock Label(string name) { return Get<TextBlock>(name); }
        static DispatcherTimer Timer(int ms) { return new DispatcherTimer { Interval = TimeSpan.FromMilliseconds(ms) }; }
        static Visibility ShowIf(bool on) { return on ? Visibility.Visible : Visibility.Collapsed; }

        [STAThread]
        static void Main(string[] args)
        {
            if (args.Length != 1 || args[0] != "--hosted") return;
            var app = new Application { ShutdownMode = ShutdownMode.OnExplicitShutdown };
            var pane = new SearchWindow();
            app.MainWindow = pane;
            pane.Connect();
            app.Run();
        }

        internal SearchWindow()
        {
            Title = "Smooth · 超级搜索";
            WindowStyle = WindowStyle.None;
            ResizeMode = ResizeMode.NoResize;
            ShowInTaskbar = false;
            WindowStartupLocation = WindowStartupLocation.CenterScreen;
            Background = Row.Paint("#182331");
            UseLayoutRounding = true;
            var area = SystemParameters.WorkArea;
            Width = Math.Min(1140, area.Width * .96);
            Height = Math.Min(748, area.Height * .92);
            using (var stream = Assembly.GetExecutingAssembly().GetManifestResourceStream("Search.xaml"))
                view = (Grid)XamlReader.Load(stream);
            if (Width < 960 || Height < 570)
            {
                view.Width = Math.Max(960, Width);
                view.Height = Math.Max(570, Height);
                Content = new Viewbox { Child = view, Stretch = Stretch.Uniform };
            }
            else Content = view;
            query = Get<TextBox>("Query");
            results = Get<ListBox>("Results");
            viewer = Get<ContentControl>("Viewer");
            output = new StreamWriter(Console.OpenStandardOutput(), new UTF8Encoding(false)) { AutoFlush = true };
            SourceInitialized += delegate {
                var h = new WindowInteropHelper(this).Handle;
                int dark = 1, round = 2, backdrop = 3;
                DwmSetWindowAttribute(h, 20, ref dark, 4);
                DwmSetWindowAttribute(h, 33, ref round, 4);
                if (DwmSetWindowAttribute(h, 38, ref backdrop, 4) == 0) {
                    HwndSource.FromHwnd(h).CompositionTarget.BackgroundColor = Colors.Transparent;
                    Background = Brushes.Transparent;
                }
            };
            Closed += delegate { Application.Current.Shutdown(); };
            Deactivated += delegate {
                if (!dragging && ready && IsVisible && !Btn("Sort").ContextMenu.IsOpen) Dismiss();
            };
            Get<DockPanel>("Header").MouseLeftButtonDown += delegate(object s, MouseButtonEventArgs e) {
                if (e.LeftButton == MouseButtonState.Pressed && !(e.OriginalSource is System.Windows.Controls.Primitives.TextBoxBase)
                    && !query.IsMouseOver && !Btn("Clear").IsMouseOver && !Btn("Exit").IsMouseOver && !Btn("Shortcut").IsMouseOver) DragMove();
            };
            foreach (var title in new[] { "全部", "文件", "文件夹", "Excel", "Word", "PDF", "图片" }) {
                int index = tabs.Count;
                var tab = new Button { Content = title, Margin = new Thickness(0,0,5,0), Padding = new Thickness(15,5,15,5) };
                tab.Click += delegate { category = index; StyleTabs(); Change(); query.Focus(); };
                tabs.Add(tab);
                Get<StackPanel>("Tabs").Children.Add(tab);
            }
            StyleTabs();
            var menu = new ContextMenu { PlacementTarget = Btn("Sort"), Placement = System.Windows.Controls.Primitives.PlacementMode.Bottom };
            Btn("Sort").ContextMenu = menu;
            for (int i = 0; i < sorts.Length; i++) {
                int id = i;
                var item = new MenuItem { Header = sorts[i] };
                item.Click += delegate { sort = id; Btn("Sort").Content = "排序   ·   " + sorts[id] + "    ▾"; Change(); query.Focus(); };
                menu.Items.Add(item);
            }
            Btn("Sort").Click += delegate { menu.IsOpen = true; };
            Btn("Exit").Click += delegate { Dismiss(); };
            Btn("Shortcut").Click += delegate { EditShortcut(); };
            Btn("CancelKey").Click += delegate { EndEdit(); };
            Btn("DefaultKey").Click += delegate { Choose("Ctrl+F"); };
            Btn("ExtraKey").Click += delegate { Choose("Ctrl+Shift+F"); };
            Btn("OldKey").Click += delegate { Choose("Alt+Space"); };
            Btn("NoKey").Click += delegate { Choose(""); };
            Btn("SaveKey").Click += delegate { SaveShortcut(); };
            Btn("Clear").Click += delegate { query.Clear(); query.Focus(); };
            Btn("Forget").Click += delegate {
                Try(delegate { Files.ClearHistory(); Change(); Toast("已清除本应用的使用记录，保留系统最近项目"); });
            };
            Btn("More").Click += delegate { limit = Math.Min(500,limit + 100); StartQuery(); };
            Btn("Pin").Click += delegate { TogglePin(); };
            Btn("Locate").Click += delegate { Reveal(); };
            Btn("Copy").Click += delegate { Copy(); };
            Btn("Open").Click += delegate { OpenFile(); };
            Btn("Prev").Click += delegate { Flip(-1); };
            Btn("Next").Click += delegate { Flip(1); };
            query.TextChanged += delegate { if (!reset) Change(); };
            results.SelectionChanged += delegate { SelectRow(); };
            results.PreviewMouseLeftButtonDown += MouseDownRow;
            results.PreviewMouseMove += DragRow;
            results.PreviewMouseLeftButtonUp += delegate { pressed = null; };
            results.MouseDoubleClick += delegate(object s, MouseButtonEventArgs e) {
                var row = At(e.OriginalSource);
                if (e.ChangedButton == MouseButton.Left && row != null) {
                    e.Handled = true;
                    results.SelectedItem = row;
                    pressed = null;
                    OpenFile();
                }
            };
            PreviewKeyDown += Keys;
            typing.Tick += delegate { typing.Stop(); StartQuery(); };
            selection.Tick += delegate { selection.Stop(); PreviewFile(); };
            restore.Tick += delegate { restore.Stop(); Label("Status").Text = status; };
        }

        static string ShortcutName(string chord)
        {
            return String.IsNullOrEmpty(chord) ? "已关闭" : chord.Replace("+"," + ").Replace("Space","空格");
        }
        void SetShortcut(string chord)
        {
            shortcut = chord;
            Btn("Shortcut").Content = "快捷键   " + ShortcutName(chord);
        }
        void EditShortcut()
        {
            Get<Border>("Editor").Visibility = Visibility.Visible;
            query.IsEnabled = false;
            Keyboard.Focus(this);
            Choose(shortcut);
        }
        void EndEdit()
        {
            Get<Border>("Editor").Visibility = Visibility.Collapsed;
            query.IsEnabled = true;
            if (IsVisible) query.Focus();
        }
        void Choose(string chord)
        {
            if (pendingKey) return;
            choice = chord;
            Label("Choice").Text = ShortcutName(chord);
            Label("KeyNote").Text = chord == "Ctrl+F"
                ? "这是全局快捷键。启用后，浏览器和 Office 里的 Ctrl + F 将打开超级搜索。"
                : chord == "" ? "关闭后，仍可双击普通胶囊打开搜索。" : "保存后立即在全局生效。支持 Ctrl 或 Alt 搭配字母、数字、空格或 F1–F11，也可加 Shift。";
            Btn("SaveKey").IsEnabled = true;
        }
        void SaveShortcut()
        {
            if (pendingKey || !Btn("SaveKey").IsEnabled) return;
            pendingKey = true;
            Btn("SaveKey").IsEnabled = false;
            Label("KeyNote").Text = "正在保存…";
            try { output.WriteLine(json.Serialize(new { shortcut = choice })); }
            catch (IOException) { pendingKey = false; Label("KeyNote").Text = "连接已断开，请重新打开窗口。"; }
        }
        void RecordKey(KeyEventArgs e)
        {
            e.Handled = true;
            if (pendingKey || e.IsRepeat) return;
            Key key = e.Key == Key.System ? e.SystemKey : e.Key;
            if (key == Key.Escape) { EndEdit(); return; }
            if (key == Key.Enter && Keyboard.Modifiers == ModifierKeys.None) { SaveShortcut(); return; }
            int vk = KeyInterop.VirtualKeyFromKey(key);
            var held = Keyboard.Modifiers;
            if (vk >= 160 && vk <= 165) return;
            bool ctrl = (held & ModifierKeys.Control) != 0, alt = (held & ModifierKeys.Alt) != 0;
            bool shift = (held & ModifierKeys.Shift) != 0;
            string name = (vk >= 65 && vk <= 90 || vk >= 48 && vk <= 57) ? ((char)vk).ToString() :
                          vk == 32 ? "Space" : vk >= 112 && vk <= 122 ? "F" + (vk-111) : "";
            if ((!ctrl && !alt) || (held & ModifierKeys.Windows) != 0 || name == "" || (!ctrl && !shift && name == "F4")) {
                Label("KeyNote").Text = "请按 Ctrl 或 Alt 搭配字母、数字、空格或 F1–F11，可加 Shift。保留系统组合键 Alt + F4。";
                Btn("SaveKey").IsEnabled = false;
                return;
            }
            Choose((ctrl ? "Ctrl+" : "") + (alt ? "Alt+" : "") + (shift ? "Shift+" : "") + name);
        }
        void Connect()
        {
            // Only the parent Smooth process can send results over this inherited pipe.
            Task.Run(delegate {
                try {
                    using (var reader = new StreamReader(Console.OpenStandardInput(), Encoding.UTF8)) {
                        string line;
                        while (!String.IsNullOrEmpty(line = reader.ReadLine())) {
                            string captured = line;
                            Dispatcher.BeginInvoke(new Action(delegate {
                                try { Receive(json.Deserialize<Dictionary<string,object>>(captured)); }
                                catch { inFlight = false; Toast("无法读取查询结果"); }
                            }));
                        }
                    }
                }
                catch (IOException) { }
                Dispatcher.BeginInvoke(new Action(delegate { Application.Current.Shutdown(); }));
            });
        }

        void Present(bool recent)
        {
            Files.ShowRecent = recent;
            ready = false;
            reset = true;
            query.Clear();
            category = 0; sort = 0;
            Btn("Sort").Content = "排序   ·   相关度    ▾";
            StyleTabs();
            reset = false;
            Change();
            Show();
            Topmost = true;
            Activate();
            SetForegroundWindow(new WindowInteropHelper(this).Handle);
            Topmost = false;
            query.Focus(); Keyboard.Focus(query);
            if (SystemParameters.ClientAreaAnimation) view.BeginAnimation(OpacityProperty, new DoubleAnimation(.35,1,TimeSpan.FromMilliseconds(140)));
            ready = true;
        }
        void Dismiss()
        {
            ready = false;
            Hide();
            EndEdit();
            seq++; previewId++;
            typing.Stop(); selection.Stop(); restore.Stop();
            queued = false;
            reset = true; query.IsUndoEnabled = false; query.Clear(); query.IsUndoEnabled = true; reset = false;
            results.ItemsSource = null;
            foreach (string key in new[] { "Title", "Caption", "Info" }) {
                Label(key).Text = ""; Label(key).ToolTip = null;
            }
            Interlocked.Exchange(ref requested, null);
            pressed = null;
            viewer.Content = null;
        }
        void StyleTabs()
        {
            for (int i = 0; i < tabs.Count; ++i) {
                tabs[i].Background = i == category ? Row.Paint("#27544F") : Brushes.Transparent;
                tabs[i].Foreground = Row.Paint(i == category ? "#96F4D8" : "#BCC8D7");
                tabs[i].FontWeight = i == category ? FontWeights.SemiBold : FontWeights.Normal;
            }
        }
        void Status(string text) { status = text; if (!restore.IsEnabled) Label("Status").Text = text; }
        void Toast(string text)
        {
            restore.Stop(); Label("Status").Text = text; restore.Start();
        }
        void Try(Action action)
        {
            try { action(); }
            catch (Exception ex) { Toast(ex is InvalidOperationException && ex.Message.Length < 38 ? ex.Message : "操作未完成，请检查文件位置或访问权限"); }
        }

        void Change()
        {
            seq++; queued = false; limit = 100; pressed = null;
            typing.Stop();
            if (zoom) Zoom();
            bool home = String.IsNullOrWhiteSpace(query.Text);
            Label("Hint").Visibility = ShowIf(query.Text.Length == 0);
            Btn("Clear").Visibility = ShowIf(query.Text.Length > 0);
            Btn("Forget").Visibility = ShowIf(home && Files.ShowRecent);
            Btn("More").Visibility = Visibility.Collapsed;
            results.ItemsSource = null;
            SelectRow();
            Label("Count").Text = home ? "置顶与最近" : "正在搜索";
            Label("Empty").Text = "";
            Status(home ? "本机文件" : "正在查询索引…");
            if (home) LoadHome(seq, category, sort);
            else typing.Start();
        }
        static readonly string[] types = { "", "", "", "xls;xlsx;xlsm;xlsb;xlt;xltx;xltm;csv","doc;docx;docm;dot;dotx;dotm;rtf","pdf","jpg;jpeg;jpe;png;gif;webp;bmp;tif;tiff;ico;avif;heic;heif;svg" };
        static bool Matches(Row r, int tab)
        {
            if (tab == 0) return true;
            if (tab <= 2) return r.Folder == (tab == 2);
            return !r.Folder && types[tab].Split(';').Contains(Path.GetExtension(r.Full).TrimStart('.'), StringComparer.OrdinalIgnoreCase);
        }
        async void LoadHome(int id, int tab, int order)
        {
            try {
                var rows = await Task.Run(delegate {
                    IEnumerable<Row> all = Files.Home().Select(p => new Row(p,Directory.Exists(p))).Where(r => Matches(r,tab));
                    if (order == 1) all = all.OrderByDescending(r => File.GetLastWriteTimeUtc(r.Full));
                    if (order == 2) all = all.OrderByDescending(r => { try { return new FileInfo(r.Full).Length; } catch { return 0L; } });
                    if (order == 3) all = all.OrderBy(r => r.Name);
                    return all.OrderByDescending(r => Files.Pinned(r.Full)).ToList();
                });
                if (id == seq) Display(rows, true, "本机文件");
            } catch { if (id == seq) Toast("最近文件暂不可用，请直接输入关键词"); }
        }

        void StartQuery()
        {
            if (inFlight) { queued = true; return; }
            var q = query.Text.Trim();
            if (q.Length == 0) return;
            inFlight = true;
            Btn("More").Visibility = Visibility.Collapsed;
            try { output.WriteLine(json.Serialize(new { seq, q, category, sort, limit })); }
            catch (IOException) { inFlight = false; Toast("索引服务已断开，请重新打开搜索"); }
        }
        void Receive(Dictionary<string,object> data)
        {
            if (data.ContainsKey("saved")) {
                pendingKey = false;
                SetShortcut((string)data["saved"]);
                string error = (string)data["error"];
                if (error.Length > 0) {
                    Label("KeyNote").Text = error;
                    Btn("SaveKey").IsEnabled = true;
                } else if (Editing) {
                    EndEdit();
                    Toast("快捷键已保存");
                }
                return;
            }
            if (data.ContainsKey("show")) {
                SetShortcut((string)data["shortcut"]);
                if (Editing && IsVisible) { Choose(shortcut); return; }
                Present((bool)data["recent"]);
                if ((bool)data["edit"]) EditShortcut();
                return;
            }
            inFlight = false;
            if (queued) { queued = false; StartQuery(); return; }
            if (Convert.ToInt32(data["seq"]) != seq) return;
            var rows = new List<Row>();
            foreach (System.Collections.IList fields in (System.Collections.IEnumerable)data["items"]) {
                try { rows.Add(new Row((string)fields[0], (bool)fields[1])); }
                catch (ArgumentException) { }
            }
            Display(rows,false,data["source"] + "    ·    " + data["ms"] + " ms");
        }
        void Display(List<Row> rows, bool home, string engine)
        {
            int old = Math.Max(0, results.SelectedIndex);
            results.ItemsSource = rows;
            Status(engine);
            string title = home ? (Files.ShowRecent ? "置顶、常用与最近" : "已置顶") : "搜索结果";
            Label("Count").Text = title + "    ·    " + rows.Count + (rows.Count == limit && !home ? "+" : "");
            Label("Empty").Text = rows.Count > 0 ? "" : home ? "暂无此类常用或置顶文件\n输入文件名开始搜索" : "没有找到匹配文件\n试试更短的关键词或切换到「全部」";
            Btn("More").Visibility = ShowIf(!home && rows.Count == limit && limit < 500);
            if (rows.Count > 0) MoveTo(Math.Min(old, rows.Count-1));
        }

        void SelectRow()
        {
            ++previewId; selection.Stop(); page = 0; pages = 1;
            Interlocked.Exchange(ref requested,null);
            var row = Current;
            Get<Grid>("Details").Visibility = ShowIf(row != null);
            Get<StackPanel>("Intro").Visibility = ShowIf(row == null);
            Get<StackPanel>("Pager").Visibility = Visibility.Collapsed;
            viewer.Content = null;
            if (row == null) return;
            Label("Title").Text = row.Name;
            Label("Title").ToolTip = row.Full;
            Label("Caption").Text = row.Full;
            Label("Caption").ToolTip = row.Full;
            Label("Info").Text = "正在读取文件信息…";
            Btn("Open").Content = Files.CanOpen(row.Full,row.Folder) ? "打开   ↵" : "仅定位   ↵";
            Btn("Pin").Content = Files.Pinned(row.Full) ? "取消置顶" : "置顶";
            selection.Start();
        }
        static string Size(long bytes)
        {
            double n = bytes;
            string[] names = { "B", "KB", "MB", "GB", "TB" };
            int i = 0;
            while (n >= 1024 && i < 4) { n /= 1024; i++; }
            return n.ToString(i == 0 ? "0" : "0.#") + " " + names[i];
        }

        // A single STA owns preview generation. When arrowing through the list, keep
        // only the newest queued selection, and reject old completions on the UI thread.
        readonly AutoResetEvent wake = new AutoResetEvent(false);
        Action requested;
        Thread previewWorker;
        void PreviewFile()
        {
            Row row = Current;
            if (row == null) return;
            int request = ++previewId, number = page;
            string path = row.Full;
            if (previewWorker == null) {
                previewWorker = new Thread(new ThreadStart(delegate {
                    while (true) {
                        wake.WaitOne();
                        Action work = Interlocked.Exchange(ref requested,null);
                        if (work != null) work();
                    }
                })) { IsBackground = true, Name = "Smooth local preview" };
                previewWorker.SetApartmentState(ApartmentState.STA);
                previewWorker.Start();
            }
            Interlocked.Exchange(ref requested,delegate {
                PreviewData data;
                string metadata = "";
                try {
                    if (!Files.Local(path)) throw new IOException();
                    metadata = "    ·    " + (row.Folder ? "" : Size(new FileInfo(path).Length) + "    ·    ") + File.GetLastWriteTime(path).ToString("yyyy-MM-dd  HH:mm");
                    data = row.Folder ? new PreviewData { Caption = "文件夹", Text = path } : Preview.Load(path, number);
                } catch {
                    data = new PreviewData { Caption = "未预览", Text = "文件已移动、不可访问，或不是普通本地文件。" };
                }
                Dispatcher.BeginInvoke(new Action(delegate {
                    if (request != previewId || Current != row || !IsVisible) return;
                    Label("Info").Text = data.Caption + metadata;
                    pages = Math.Max(1, data.Pages);
                    page = Math.Min(page, pages - 1);
                    Get<StackPanel>("Pager").Visibility = ShowIf(pages > 1);
                    Label("Page").Text = (page+1) + " / " + pages;
                    Btn("Next").IsEnabled = page < pages - 1; Btn("Prev").IsEnabled = page > 0;
                    try { Render(data); }
                    catch { viewer.Content = new TextBlock { Text = "当前内容无法显示" }; }
                }));
            });
            wake.Set();
        }
        void Render(PreviewData data)
        {
            if (data.Image != null) {
                viewer.Content = new Image { Source = data.Image, Stretch = Stretch.Uniform };
                return;
            }
            var scroll = new ScrollViewer { VerticalScrollBarVisibility = ScrollBarVisibility.Auto, HorizontalScrollBarVisibility = ScrollBarVisibility.Disabled };
            if (data.Rows != null && data.Rows.Length > 0) {
                var table = new Grid { HorizontalAlignment = HorizontalAlignment.Left, VerticalAlignment = VerticalAlignment.Top };
                int columns = data.Rows.Max(r => r.Length);
                for (int i=0; i<columns; i++) table.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto, MinWidth = 80, MaxWidth = 245 });
                for (int i=0; i<data.Rows.Length; i++) {
                    table.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
                    for (int j=0; j<data.Rows[i].Length; j++) {
                        string value = data.Rows[i][j];
                        var cell = new Border { Background = Row.Paint(i == 0 ? "#25524F" : (i%2 == 1 ? "#162332" : "#1B2939")), Margin = new Thickness(0,0,1,1), Padding = new Thickness(10,7,10,7) };
                        cell.Child = new TextBlock { Text = value, ToolTip = value, FontSize = 13, Foreground = Row.Paint(i == 0 ? "#9FF0D3" : "#D7E2F0"), TextTrimming = TextTrimming.CharacterEllipsis, MaxHeight = 40 };
                        Grid.SetColumn(cell,j); Grid.SetRow(cell,i); table.Children.Add(cell);
                    }
                }
                scroll.HorizontalScrollBarVisibility = ScrollBarVisibility.Auto; scroll.Content = table;
            } else {
                scroll.Content = new TextBlock { Text = data.Text ?? "暂无可预览的内容", TextWrapping = TextWrapping.Wrap, LineHeight = 25, Padding = new Thickness(9), Foreground = Row.Paint("#DFE8F4") };
            }
            viewer.Content = scroll;
        }
        void Flip(int step)
        {
            if (page+step < 0 || page+step >= pages) return;
            page += step; PreviewFile();
        }
        void Zoom()
        {
            if (!zoom && Current == null) return;
            zoom = !zoom;
            var left = (Grid)results.Parent;
            var parent = (Grid)left.Parent;
            var detail = (Border)Get<Grid>("Details").Parent;
            left.Visibility = ShowIf(!zoom);
            parent.ColumnDefinitions[0].Width = new GridLength(zoom ? 0 : 48,GridUnitType.Star);
            detail.Margin = new Thickness(zoom ? 22 : 5,5,22,13);
            query.Focus();
        }
        void MoveTo(int index)
        {
            if (results.Items.Count == 0) return;
            results.SelectedIndex = Math.Max(0,Math.Min(index,results.Items.Count-1));
            results.ScrollIntoView(results.SelectedItem);
        }
        void TogglePin()
        {
            var r = Current;
            if (r == null) return;
            Try(delegate {
                Files.Toggle(r.Full);
                if (String.IsNullOrWhiteSpace(query.Text)) Change();
                else { results.Items.Refresh(); Btn("Pin").Content = Files.Pinned(r.Full) ? "取消置顶" : "置顶"; }
                Toast(Files.Pinned(r.Full) ? "已置顶到首页" : "已取消置顶");
            });
        }
        void Copy()
        {
            var r = Current;
            if (r != null) Try(delegate { Files.Copy(r.Full); Toast("已复制完整路径"); });
        }
        void Reveal()
        {
            var r = Current;
            if (r != null) Try(delegate { Files.Reveal(r.Full); Dismiss(); });
        }
        void OpenFile()
        {
            var r = Current;
            if (r != null) Try(delegate { Files.Open(r.Full); Dismiss(); });
        }
        Row At(object original)
        {
            var box = ItemsControl.ContainerFromElement(results, original as DependencyObject) as ListBoxItem;
            return box == null ? null : box.DataContext as Row;
        }
        void MouseDownRow(object sender, MouseButtonEventArgs e)
        {
            pressed = At(e.OriginalSource);
            if (pressed != null) results.SelectedItem = pressed;
            start = e.GetPosition(results);
        }
        void DragRow(object sender, MouseEventArgs e)
        {
            var r = pressed;
            if (r == null || r != Current || dragging || e.LeftButton != MouseButtonState.Pressed) return;
            var delta = e.GetPosition(results) - start;
            if (Math.Abs(delta.X) < SystemParameters.MinimumHorizontalDragDistance && Math.Abs(delta.Y) < SystemParameters.MinimumVerticalDragDistance) return;
            dragging = true; pressed = null;
            try { Try(delegate { Files.Drag(results, r.Full); }); }
            finally { dragging = false; if (!IsActive) Dismiss(); }
        }
        void Keys(object sender, KeyEventArgs e)
        {
            if (Editing) { RecordKey(e); return; }
            if (e.Key == Key.ImeProcessed || e.Key == Key.DeadCharProcessed) return;
            bool ctrl = Keyboard.Modifiers == ModifierKeys.Control;
            if (ctrl && e.Key == Key.C && query.SelectionLength == 0) Copy();
            else if (ctrl && e.Key == Key.Enter) Reveal();
            else if (ctrl && e.Key == Key.P) TogglePin();
            else if (Keyboard.Modifiers != ModifierKeys.None) return;
            else if (e.Key == Key.Escape) { if (zoom) Zoom(); else Dismiss(); }
            else if (e.Key == Key.Tab) Zoom();
            else if (e.Key == Key.Up) MoveTo(results.SelectedIndex-1);
            else if (e.Key == Key.Down) MoveTo(results.SelectedIndex+1);
            else if (e.Key == Key.PageDown) { if (pages > 1) Flip(1); else MoveTo(results.SelectedIndex+7); }
            else if (e.Key == Key.PageUp) { if (pages > 1) Flip(-1); else MoveTo(results.SelectedIndex-7); }
            else if (e.Key == Key.Enter) OpenFile();
            else {
                if (!query.IsKeyboardFocusWithin && e.Key != Key.System) query.Focus();
                return;
            }
            e.Handled = true;
        }
    }
}
