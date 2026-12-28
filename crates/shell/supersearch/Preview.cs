// Read-only previews. No Office automation, external relationships, temporary files or shell handlers.
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.IO.Compression;
using System.Linq;
using System.Text;
using System.Threading;
using System.Windows.Media.Imaging;
using System.Xml;
using System.Xml.Linq;
using Windows.Data.Pdf;
using Windows.Foundation;
using Windows.Storage.Streams;

namespace SmoothSearch
{
    internal sealed class PreviewData
    {
        internal string Text;
        internal string[][] Rows;
        internal BitmapSource Image;
        internal int Pages = 1;
        internal string Caption;
    }

    internal static class Preview
    {
        const int MB = 1024 * 1024;
        const int MaxRows = 32, MaxCols = 12;

        static PreviewData Message(string text)
        {
            return new PreviewData { Caption = "文件信息", Text = text };
        }

        // Run on a worker. Never hydrate cloud placeholders just because the selection changed.
        internal static PreviewData Load(string path, int page)
        {
            try
            {
                if (String.IsNullOrEmpty(path) || path.Length < 3 || path[1] != ':' ||
                    path[2] != '\\' || path.IndexOf(':', 2) >= 0)
                    return Message("仅预览本地文件");
                path = Path.GetFullPath(path);
                var drive = new DriveInfo(Path.GetPathRoot(path));
                if (drive.DriveType != DriveType.Fixed && drive.DriveType != DriveType.Removable)
                    return Message("仅预览本地文件");
                // Check from the root down, so inspecting a descendant cannot follow an
                // unchecked parent symlink, including links to a remote share.
                var chain = new Stack<string>();
                for (string p = path; p != null; p = Path.GetDirectoryName(p)) chain.Push(p);
                foreach (var p in chain)
                {
                    // Files with reparse points may resolve to nonlocal resources.
                    if ((File.GetAttributes(p) & (FileAttributes.ReparsePoint | FileAttributes.Offline |
                            (FileAttributes)0x40000 | (FileAttributes)0x400000)) != 0)
                        return Message("不自动读取链接和云端占位文件");
                }
                if (Directory.Exists(path)) return Message("文件夹");
                string ext = Path.GetExtension(path).ToLowerInvariant();
                if (ext == ".doc" || ext == ".xls" || ext == ".xlsb" || ext == ".wps" || ext == ".et")
                    return Message("此格式暂不支持预览，请用原应用查看");
                using (var file = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete))
                {
                    if (file.Length == 0) return Message("空文件");
                    switch (ext)
                    {
                        case ".txt": case ".md": case ".log": case ".csv": case ".tsv":
                        case ".json": case ".xml": case ".toml": case ".yaml": case ".yml":
                        case ".py": case ".js": case ".rs": case ".cs": case ".ini":
                        case ".sql": case ".html": case ".css": case ".bas":
                            return Plain(file);
                    }
                    if (file.Length > 32 * MB) return Message("文件超过 32 MB，请用原应用查看");
                    switch (ext)
                    {
                        case ".docx": case ".docm": case ".xlsx": case ".xlsm":
                            using (var zip = new ZipArchive(file, ZipArchiveMode.Read))
                            {
                                if (zip.Entries.Count > 8192) return Message("文档结构过大，已跳过预览");
                                return ext.StartsWith(".doc") ? Word(zip) : Excel(zip, page);
                            }
                        case ".pdf": return Pdf(file, page);
                        case ".bmp": case ".jpg": case ".jpeg": case ".png": case ".tiff":
                        case ".tif": case ".gif": case ".webp": case ".heic":
                            return Picture(file);
                        default: return Message("此格式暂不支持预览");
                    }
                }
            }
            catch (UnauthorizedAccessException) { return Message("没有文件读取权限"); }
            catch (FileNotFoundException) { return Message("文件已移动或删除"); }
            catch (TimeoutException) { return Message("预览超时，请用原应用查看"); }
            catch (Exception) { return Message("无法读取预览，文件可能受保护、已损坏或格式不受支持"); }
        }

        static PreviewData Plain(Stream file)
        {
            const int chars = 12000;
            string text;
            try { text = ReadText(file, new UTF8Encoding(false, true), chars); }
            catch (DecoderFallbackException)
            {
                file.Position = 0;
                text = ReadText(file, Encoding.GetEncoding(936), chars);
            }
            if (text.IndexOf('\0') >= 0) return Message("无法预览二进制内容");
            return new PreviewData { Caption = text.Length >= chars ? "文本节选" : "文本", Text = text };
        }

        static string ReadText(Stream file, Encoding encoding, int limit)
        {
            using (var reader = new StreamReader(file, encoding, true, 4096, true))
            {
                var buf = new char[limit];
                return new string(buf, 0, reader.ReadBlock(buf, 0, limit));
            }
        }

        static XmlReader Part(ZipArchive zip, string name, int maxBytes)
        {
            var entry = zip.GetEntry(name);
            if (entry == null || entry.Length > maxBytes) throw new InvalidDataException();
            return XmlReader.Create(entry.Open(), new XmlReaderSettings {
                DtdProcessing = DtdProcessing.Prohibit, XmlResolver = null,
                MaxCharactersInDocument = maxBytes, CloseInput = true
            });
        }

        static PreviewData Word(ZipArchive zip)
        {
            var text = new StringBuilder();
            using (var r = Part(zip, "word/document.xml", 24 * MB))
            {
                while (text.Length < 12000 && r.Read())
                {
                    if (r.NodeType == XmlNodeType.Element)
                    {
                        if (r.LocalName == "t" && !r.IsEmptyElement && r.Read())
                            text.Append(r.Value, 0, Math.Min(12000 - text.Length, r.Value.Length));
                        else if (r.LocalName == "tab") text.Append('\t');
                        else if (r.LocalName == "br") text.AppendLine();
                    }
                    else if (r.NodeType == XmlNodeType.EndElement && r.LocalName == "p") text.AppendLine();
                }
            }
            var body = text.ToString().Trim();
            return new PreviewData {
                Caption = text.Length >= 12000 ? "Word · 正文节选" : "Word · 正文",
                Text = body.Length == 0 ? "文档内没有可显示的正文" : body
            };
        }

        static XElement Metadata(ZipArchive zip, string part)
        {
            using (var r = Part(zip, part, MB)) return XElement.Load(r);
        }

        static PreviewData Excel(ZipArchive zip, int page)
        {
            // Follow internal worksheet IDs, not the physical order of sheet*.xml entries.
            var book = Metadata(zip, "xl/workbook.xml");
            var rels = Metadata(zip, "xl/_rels/workbook.xml.rels").Elements()
                .Where(x => ((string)x.Attribute("Type") ?? "").EndsWith("/worksheet", StringComparison.Ordinal)
                    && (string)x.Attribute("TargetMode") != "External")
                .ToDictionary(x => (string)x.Attribute("Id"), x => (string)x.Attribute("Target"));
            var sheets = book.Descendants().Where(x => x.Name.LocalName == "sheet"
                    && ((string)x.Attribute("state") ?? "visible") == "visible")
                .Select(x => new { Name = (string)x.Attribute("name"),
                    Id = (string)x.Attributes().FirstOrDefault(a => a.Name.LocalName == "id") })
                .Where(s => s.Id != null && rels.ContainsKey(s.Id)).ToArray();
            if (sheets.Length == 0) return Message("没有可预览的工作表");
            var sheet = sheets[Math.Max(0, Math.Min(page, sheets.Length - 1))];
            string target = rels[sheet.Id];
            string part = target.StartsWith("/") ? target.Substring(1) : "xl/" + target;
            if (!part.StartsWith("xl/worksheets/", StringComparison.Ordinal) || part.Contains(".."))
                return Message("此工作表无法预览");
            var rows = new List<string[]>();
            var shared = new Dictionary<int, List<Action<string>>>();
            int width = 0;
            using (var r = Part(zip, part, 64 * MB))
            {
                while (rows.Count < MaxRows && r.Read())
                {
                    if (r.NodeType != XmlNodeType.Element || r.LocalName != "row" || r.GetAttribute("hidden") == "1") continue;
                    var cells = new string[MaxCols];
                    int col = 0;
                    using (var row = r.ReadSubtree())
                    {
                        while (row.Read())
                        {
                            if (row.NodeType != XmlNodeType.Element || row.LocalName != "c") continue;
                            string reference = row.GetAttribute("r"), kind = row.GetAttribute("t");
                            if (!String.IsNullOrEmpty(reference))
                            {
                                int n = 0;
                                foreach (char ch in reference)
                                {
                                    if (ch < 'A' || ch > 'Z' || n > MaxCols) break;
                                    n = 26 * n + ch - 'A' + 1;
                                }
                                if (n > 0) col = n - 1;
                            }
                            if (col >= MaxCols) break;
                            int index = col++;
                            width = Math.Max(width, col);
                            string raw = CellText(row);
                            int key;
                            if (kind == "s" && Int32.TryParse(raw, out key) && key >= 0)
                            {
                                if (!shared.ContainsKey(key)) shared[key] = new List<Action<string>>();
                                shared[key].Add(value => cells[index] = value);
                            }
                            else {
                                // Excel stores cached numbers as invariant doubles. Do not show
                                // binary rounding tails or change text cells containing digits.
                                double n;
                                var inv = System.Globalization.CultureInfo.InvariantCulture;
                                if ((String.IsNullOrEmpty(kind) || kind == "n") && raw.Contains(".") &&
                                    Double.TryParse(raw, System.Globalization.NumberStyles.Float, inv, out n))
                                    raw = n.ToString("G15", inv);
                                cells[index] = kind == "b" ? (raw == "1" ? "TRUE" : "FALSE") : raw;
                            }
                        }
                    }
                    if (col > 0) rows.Add(cells);
                }
            }
            // Only retain shared strings referenced by the visible slice.
            if (shared.Count > 0)
            {
                int key = 0;
                using (var r = Part(zip, "xl/sharedStrings.xml", 32 * MB))
                {
                    while (shared.Count > 0 && r.Read())
                    {
                        if (r.NodeType != XmlNodeType.Element || r.LocalName != "si") continue;
                        List<Action<string>> destinations;
                        if (shared.TryGetValue(key, out destinations))
                        {
                            var value = CellText(r);
                            foreach (var set in destinations) set(value);
                            shared.Remove(key);
                        }
                        key++;
                    }
                }
            }
            var data = new PreviewData { Caption = "Excel · " + sheet.Name, Pages = sheets.Length };
            if (rows.Count == 0) data.Text = "工作表左侧没有可显示的数据";
            else data.Rows = rows.Select(row => row.Take(width).Select(s => s ?? "").ToArray()).ToArray();
            return data;
        }

        // Only displayed/cached values. Neither macros nor formulas are run.
        static string CellText(XmlReader parent)
        {
            var value = new StringBuilder();
            using (var r = parent.ReadSubtree())
            {
                while (value.Length < 160 && r.Read())
                {
                    if (r.NodeType == XmlNodeType.Element && (r.LocalName == "v" || r.LocalName == "t")
                        && !r.IsEmptyElement && r.Read())
                        value.Append(r.Value, 0, Math.Min(160 - value.Length, r.Value.Length));
                }
            }
            return value.ToString();
        }

        static PreviewData Picture(Stream stream)
        {
            var info = BitmapFrame.Create(stream, BitmapCreateOptions.DelayCreation | BitmapCreateOptions.IgnoreColorProfile,
                BitmapCacheOption.None);
            int w = info.PixelWidth, h = info.PixelHeight;
            if (w <= 0 || h <= 0 || (long)w * h > 40000000) return Message("图片分辨率过高，已跳过预览");
            stream.Position = 0;
            var image = new BitmapImage();
            image.BeginInit();
            image.CreateOptions = BitmapCreateOptions.IgnoreColorProfile;
            image.CacheOption = BitmapCacheOption.OnLoad;
            if (Math.Max(w, h) > 1600)
            {
                if (w >= h) image.DecodePixelWidth = 1600;
                else image.DecodePixelHeight = 1600;
            }
            image.StreamSource = stream;
            image.EndInit();
            image.Freeze();
            return new PreviewData { Caption = w + " × " + h, Image = image };
        }

        // Built-in Windows PDF renderer. Use stream APIs so a preview never locks the original.
        static PreviewData Pdf(FileStream file, int page)
        {
            using (var source = new InMemoryRandomAccessStream())
            {
                using (var writer = new DataWriter(source))
                {
                    long length = file.Length;
                    if (length > 32 * MB) throw new InvalidDataException();
                    var bytes = new byte[checked((int)length)];
                    int pos = 0, n;
                    while ((n = file.Read(bytes, pos, bytes.Length - pos)) > 0) pos += n;
                    if (pos != bytes.Length) throw new EndOfStreamException();
                    writer.WriteBytes(bytes);
                    var save = writer.StoreAsync();
                    Wait(save);
                    save.GetResults();
                    writer.DetachStream();
                }
                source.Seek(0);
                var load = PdfDocument.LoadFromStreamAsync(source);
                Wait(load);
                var document = load.GetResults();
                int count = checked((int)document.PageCount);
                if (count < 1) return Message("PDF 没有可显示的页面");
                using (var sheet = document.GetPage((uint)Math.Max(0, Math.Min(page, count - 1))))
                using (var output = new InMemoryRandomAccessStream())
                {
                    var size = sheet.Size;
                    double scale = Math.Min(1024.0 / size.Width, 1440.0 / size.Height);
                    if (!(scale > 0 && size.Width > 0 && size.Height > 0)) throw new InvalidDataException();
                    var options = new PdfPageRenderOptions {
                        DestinationWidth = (uint)Math.Max(1, size.Width * scale),
                        DestinationHeight = (uint)Math.Max(1, size.Height * scale)
                    };
                    var draw = sheet.RenderToStreamAsync(output, options);
                    Wait(draw);
                    draw.GetResults();
                    if (output.Size > 12 * MB) throw new InvalidDataException();
                    output.Seek(0);
                    using (var reader = new DataReader(output))
                    {
                        var read = reader.LoadAsync((uint)output.Size);
                        Wait(read);
                        byte[] bytes = new byte[read.GetResults()];
                        reader.ReadBytes(bytes);
                        using (var stream = new MemoryStream(bytes))
                        {
                            var result = Picture(stream);
                            result.Caption = "PDF";
                            result.Pages = count;
                            return result;
                        }
                    }
                }
            }
        }

        // The framework compiler uses split system WinMDs without the Windows SDK task adapters.
        static void Wait(IAsyncInfo operation)
        {
            var timer = Stopwatch.StartNew();
            while (operation.Status == AsyncStatus.Started)
            {
                if (timer.ElapsedMilliseconds > 4500)
                {
                    operation.Cancel();
                    throw new TimeoutException();
                }
                Thread.Sleep(5);
            }
        }
    }
}
