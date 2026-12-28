using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Text;
using System.Web.Script.Serialization;
using System.Windows;

namespace SmoothSearch
{
    internal static class Files
    {
        internal static volatile bool ShowRecent = true;
        private static readonly StringComparer Names = StringComparer.OrdinalIgnoreCase;
        private static readonly object Sync = new object();
        private static readonly string Store = Path.Combine(
            Environment.GetEnvironmentVariable("LOCALAPPDATA") ?? Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
            "Smooth", "supersearch.json");
        private static readonly HashSet<string> Documents = new HashSet<string>(
            (".doc .docx .xls .xlsx .ppt .pptx .pdf .csv .tsv .txt .md .log .rtf .odt .ods .odp " +
             ".png .jpeg .jpg .bmp .gif .webp .tiff .tif .heic .avif .mp3 .wav .flac .m4a .mp4 .mkv .mov .avi .zip .7z .rar").Split(' '), Names);

        private sealed class Visit
        {
            public string Path { get; set; }
            public int Count { get; set; }
        }

        private sealed class History
        {
            public List<string> Pins = new List<string>();
            // Newest first. Neither queries nor document contents are stored.
            public List<Visit> Recent = new List<Visit>();
        }

        private static History current;
        private static History Read()
        {
            if (current != null) return current;
            try
            {
                if (File.Exists(Store) && new FileInfo(Store).Length <= 1048576)
                {
                    var data = new JavaScriptSerializer { RecursionLimit = 8 }.Deserialize<History>(File.ReadAllText(Store));
                    if (data != null && data.Pins != null && data.Recent != null)
                    {
                        data.Pins = data.Pins.Where(DrivePath).Distinct(Names).Take(50).ToList();
                        data.Recent = data.Recent.Where(v => v != null && DrivePath(v.Path)).Take(100).ToList();
                        return current = data;
                    }
                }
            }
            catch (Exception) { /* A missing or unreadable history must not disable search. */ }
            return current = new History();
        }

        // Only tiny local metadata writes run under this lock. Never resolve shortcuts or
        // check a result's existence while holding it, as Pinned() also runs during drawing.
        private static void Change(Action<History> edit)
        {
            lock (Sync)
            {
                History old = Read();
                var data = new History { Pins = old.Pins.ToList(), Recent = old.Recent.ToList() };
                edit(data);
                Directory.CreateDirectory(Path.GetDirectoryName(Store));
                string temp = Store + "." + Guid.NewGuid().ToString("N") + ".tmp";
                try
                {
                    File.WriteAllText(temp, new JavaScriptSerializer().Serialize(data));
                    if (File.Exists(Store)) File.Replace(temp, Store, null);
                    else File.Move(temp, Store);
                    current = data;
                }
                finally { if (File.Exists(temp)) File.Delete(temp); }
            }
        }

        internal static bool Pinned(string path)
        {
            lock (Sync) return Read().Pins.Contains(path, Names);
        }

        internal static void Toggle(string path)
        {
            if (!Pinned(path)) RequireLocal(path);
            Change(data =>
            {
                if (data.Pins.RemoveAll(p => Names.Equals(p, path)) != 0) return;
                if (data.Pins.Count >= 50) throw new InvalidOperationException("最多可置顶 50 个项目，请先取消一个置顶。");
                data.Pins.Insert(0, path);
            });
        }

        internal static void ClearHistory()
        {
            Change(data => data.Recent.Clear());
        }

        private static void Remember(string path)
        {
            Change(data =>
            {
                Visit previous = data.Recent.Find(v => Names.Equals(v.Path, path));
                data.Recent.RemoveAll(v => Names.Equals(v.Path, path));
                int count = previous == null ? 1 : 1 + Math.Min(1000000, Math.Max(0, previous.Count));
                data.Recent.Insert(0, new Visit { Path = path, Count = count });
                if (data.Recent.Count > 100) data.Recent.RemoveAt(100);
            });
        }

        internal static List<string> Home()
        {
            History data;
            lock (Sync) data = Read();
            if (!ShowRecent) return data.Pins.Where(Local).ToList();
            var frequent = data.Recent.Where(v => v.Count > 1).OrderByDescending(v => v.Count).Take(6);
            var recent = data.Recent.Select(v => v.Path);
            return data.Pins.Concat(frequent.Select(v => v.Path)).Concat(recent.Take(12))
                .Concat(WindowsRecent()).Concat(recent).Distinct(Names).Where(Local).Take(50).ToList();
        }

        private static IEnumerable<string> WindowsRecent()
        {
            FileInfo[] links;
            try
            {
                string dir = Path.Combine(Environment.GetEnvironmentVariable("APPDATA"), @"Microsoft\Windows\Recent");
                if (!Local(dir)) yield break;
                links = new DirectoryInfo(dir).EnumerateFiles("*.lnk").OrderByDescending(f => f.LastWriteTimeUtc).Take(100).ToArray();
            }
            catch (Exception) { yield break; }
            foreach (FileInfo link in links)
            {
                string path;
                try
                {
                    if (!Local(link.FullName) || link.Length > 65536) continue;
                    path = ReadTarget(File.ReadAllBytes(link.FullName));
                    if (!DrivePath(path) || !Documents.Contains(Path.GetExtension(path))) continue;
                }
                catch (Exception) { continue; }
                yield return path;
            }
        }

        // Read only the local path from a shell link's LinkInfo block. No shortcut
        // activation, icon lookup, network resolution or execution of arguments.
        private static string ReadTarget(byte[] b)
        {
            if (b.Length < 78 || BitConverter.ToInt32(b, 0) != 76) return null;
            int flags = BitConverter.ToInt32(b, 20);
            if ((flags & 2) == 0) return null;
            int start = 76 + ((flags & 1) == 0 ? 0 : 2 + BitConverter.ToUInt16(b, 76));
            if (b.Length - start < 28) return null;
            int size = BitConverter.ToInt32(b, start);
            int header = BitConverter.ToInt32(b, start + 4);
            if (size > b.Length - start || size < header || header < 28 || (b[start + 8] & 1) == 0) return null;
            int offset = header >= 36 ? BitConverter.ToInt32(b, start + 28) : 0;
            bool wide = offset != 0;
            if (!wide) offset = BitConverter.ToInt32(b, start + 16);
            if (offset < header || offset >= size) return null;
            for (int i = offset; i < size; i += wide ? 2 : 1)
            {
                if (b[start + i] == 0 && (!wide || (i + 1 < size && b[start + i + 1] == 0)))
                    return (wide ? Encoding.Unicode : Encoding.Default).GetString(b, start + offset, i - offset);
            }
            return null;
        }

        private static bool DrivePath(string path)
        {
            return !String.IsNullOrWhiteSpace(path) && path.Length >= 3 &&
                Char.IsLetter(path[0]) && path[0] < 128 && path[1] == ':' && path[2] == '\\' &&
                path.IndexOf(':', 2) < 0 && path.IndexOfAny(Path.GetInvalidPathChars()) < 0;
        }

        // Reject UNC, mapped network drives, junctions and cloud placeholders before
        // asking Windows for the next component. Skip vanished files in recent lists.
        internal static bool Local(string path)
        {
            if (!DrivePath(path)) return false;
            try
            {
                string full = Path.GetFullPath(path);
                if (!Names.Equals(path, full)) return false;
                string root = Path.GetPathRoot(full);
                DriveType type = new DriveInfo(root).DriveType;
                if (type != DriveType.Fixed && type != DriveType.Removable && type != DriveType.Ram) return false;
                string part = root;
                foreach (string name in full.Substring(root.Length).Split('\\'))
                {
                    if (name.Length == 0) continue;
                    part = Path.Combine(part, name);
                    if ((File.GetAttributes(part) & (FileAttributes.ReparsePoint | FileAttributes.Offline)) != 0) return false;
                }
                return true;
            }
            catch (Exception) { return false; }
        }

        private static void RequireLocal(string path)
        {
            if (!Local(path)) throw new IOException("项目已移动、不可用或不在本机普通文件夹中。");
        }

        internal static bool CanOpen(string path, bool folder)
        {
            return folder || Documents.Contains(Path.GetExtension(path));
        }

        internal static bool Open(string path)
        {
            RequireLocal(path);
            if (!CanOpen(path, Directory.Exists(path)))
            {
                Reveal(path);
                return false;
            }
            using (Process.Start(new ProcessStartInfo(path) { UseShellExecute = true, Verb = "open" })) { }
            if (ShowRecent)
            {
                try { Remember(path); }
                catch (IOException) { }
                catch (UnauthorizedAccessException) { }
            }
            return true;
        }

        internal static void Reveal(string path)
        {
            RequireLocal(path);
            string explorer = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.Windows), "explorer.exe");
            using (Process.Start(new ProcessStartInfo(explorer, "/select,\"" + path + "\"") { UseShellExecute = false })) { }
        }

        internal static void Copy(string path)
        {
            Clipboard.SetText(path, TextDataFormat.UnicodeText);
        }

        internal static void Drag(DependencyObject source, string path)
        {
            RequireLocal(path);
            var data = new DataObject(DataFormats.FileDrop, new[] { path });
            DragDrop.DoDragDrop(source, data, DragDropEffects.Copy);
        }
    }
}
