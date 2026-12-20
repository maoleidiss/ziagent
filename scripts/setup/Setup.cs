using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Drawing;
using System.IO;
using System.IO.Compression;
using System.Reflection;
using System.Security.Cryptography;
using System.Text;
using System.Threading;
using System.Windows.Forms;

static class SetupProgram
{
    const string AppName = "ZiAgent Desktop";
    const string Version = "__VERSION__";
    const string AppId = "__APPID__";
    const string DefaultDir = "__DEFAULTDIR__";
    const string PayloadResource = "ZiAgentPayload.zip";
    const string DefaultExe = "ziagent_desktop.exe";
    const string Marker = ".ziagent-setup.json";
    const string Manifest = ".ziagent-installed-files";
    const string Uninstaller = "Uninstall-ZiAgent.exe";
    const string ManifestHeader = "sha256:";
    const string UninstallKey = "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\" + AppId;
    static readonly Encoding Utf8 = new UTF8Encoding(false, true);
    static readonly StringComparer Names = StringComparer.OrdinalIgnoreCase;

    [STAThread]
    static int Main(string[] args)
    {
        bool silent = false; string dir = null; bool noLaunch = false; bool uninstall = false; bool noShortcuts = false;
        for (int i = 0; i < args.Length; i++)
        {
            string a = args[i];
            if (a == "/S" || a == "--silent") silent = true;
            else if (a.StartsWith("--dir=")) dir = a.Substring(6).Trim('"');
            else if ((a == "--dir" || a == "/D") && i + 1 < args.Length) dir = args[++i];
            else if (a == "--no-launch") noLaunch = true;
            else if (a == "--no-shortcuts") noShortcuts = true;
            else if (a == "--uninstall") uninstall = true;
            else if (a == "--version") { Console.WriteLine(Version); return 0; }
        }
        try
        {
#if UNINSTALLER
            if (!uninstall) throw new IOException("请在 Windows 设置的“已安装的应用”中卸载 ZiAgent Desktop。");
            dir = Path.GetDirectoryName(Assembly.GetExecutingAssembly().Location);
#endif
            if (uninstall) { Uninstall(dir, silent, noShortcuts); return 0; }
            if (!Environment.Is64BitOperatingSystem)
                throw new IOException("此安装包适用于 64 位 Windows，无法在 32 位系统上运行。");
            if (dir == null && DefaultDir.StartsWith(@"%LOCALAPPDATA%\", StringComparison.OrdinalIgnoreCase))
            {
                var local = Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData);
                if (!string.IsNullOrWhiteSpace(local)) dir = Path.Combine(local, DefaultDir.Substring(15));
            }
            if (silent)
            {
                string warning = Install(dir ?? DefaultDir, noLaunch, null, noShortcuts);
                if (warning != null) { Console.Error.WriteLine(warning); return 1; }
                return 0;
            }
        }
        catch (Exception ex)
        {
            if (silent) { Console.Error.WriteLine(ex.Message); return 1; }
            MessageBox.Show(ex.Message, AppName + " Setup", MessageBoxButtons.OK, MessageBoxIcon.Error);
            return 1;
        }
        Application.EnableVisualStyles();
        Application.SetCompatibleTextRenderingDefault(false);
        using (var form = new SetupForm(dir ?? Environment.ExpandEnvironmentVariables(DefaultDir), noLaunch, noShortcuts))
        { Application.Run(form); return form.ExitCode; }
    }

    // Inspect each component from the volume down. File.Exists and Directory.Exists alone
    // would follow junctions and treat access errors as missing files.
    static bool ExistsWithoutLinks(string path, bool directory)
    {
        FileAttributes attrs;
        try { attrs = File.GetAttributes(path); }
        catch (FileNotFoundException) { return false; }
        catch (DirectoryNotFoundException) { return false; }
        if ((attrs & FileAttributes.ReparsePoint) != 0)
            throw new IOException("无法使用链接或联接点，请检查路径：" + path);
        if (((attrs & FileAttributes.Directory) != 0) != directory)
            throw new IOException("文件与文件夹名称冲突：" + path);
        return true;
    }

    static bool ProtectedName(string name)
    {
        return Names.Equals(name, "Workspaces") || Names.Equals(name, ".ziagent");
    }

    static string Target(string dir)
    {
        if (string.IsNullOrWhiteSpace(dir)) throw new IOException("请指定安装文件夹。");
        string expanded = Environment.ExpandEnvironmentVariables(dir.Trim());
        if (System.Text.RegularExpressions.Regex.IsMatch(expanded, @"%[^%\\/]+%"))
            throw new IOException("安装目录含有未配置的环境变量，请选择具体的文件夹。");
        string target = Path.GetFullPath(expanded);
        string root = Path.GetPathRoot(target);
        target = target.TrimEnd('\\', '/');
        string home = Environment.GetFolderPath(Environment.SpecialFolder.UserProfile);
        if (target.Length <= root.Length || Names.Equals(target, home) || home.StartsWith(target + "\\", StringComparison.OrdinalIgnoreCase))
            throw new IOException("请选择独立的应用文件夹，不要使用磁盘根目录或用户主目录。");
        string path = root;
        foreach (string part in target.Substring(root.Length).Split('\\'))
        {
            if (ProtectedName(part.TrimEnd(' ', '.'))) throw new IOException("安装目录不能位于工作区或 .ziagent 用户数据目录中。");
            path = Path.Combine(path, part);
            ExistsWithoutLinks(path, true);
        }
        return target;
    }

    // Use the same rules for archive entries and previously recorded paths. Never accept
    // absolute names, parent references, NTFS streams, aliases or installer metadata.
    static string Relative(string name)
    {
        string rel = name.Replace('/', '\\');
        foreach (string part in rel.Split('\\'))
        {
            if (part.Length == 0 || part.EndsWith(".") || part.EndsWith(" ") || part.IndexOfAny(Path.GetInvalidFileNameChars()) >= 0 ||
                ProtectedName(part) || Names.Equals(part, Marker) || Names.Equals(part, Manifest) || part.Contains("~"))
                throw new IOException("安装包或文件清单包含不安全的路径：" + name);
        }
        return rel;
    }

    static bool CheckFile(string target, string rel, bool directory = false)
    {
        string path = target;
        string[] parts = rel.Split('\\');
        for (int i = 0; i < parts.Length; i++)
        {
            path = Path.Combine(path, parts[i]);
            if (!ExistsWithoutLinks(path, directory || i < parts.Length - 1)) return false;
        }
        return true;
    }

    static ZipArchive OpenPayload()
    {
        Stream stream = Assembly.GetExecutingAssembly().GetManifestResourceStream(PayloadResource);
        if (stream == null) throw new IOException("安装包缺失，请重新下载安装程序。");
        return new ZipArchive(stream, ZipArchiveMode.Read);
    }

    static Dictionary<string, ZipArchiveEntry> Payload(ZipArchive zip)
    {
        var entries = new Dictionary<string, ZipArchiveEntry>(Names);
        foreach (ZipArchiveEntry entry in zip.Entries)
        {
            if (!string.IsNullOrEmpty(entry.Name)) entries.Add(Relative(entry.FullName), entry);
        }
        if (!entries.ContainsKey(DefaultExe)) throw new IOException("安装包中缺少 " + DefaultExe);
        return entries;
    }

    static string ManifestChecksum(IEnumerable<string> paths)
    {
        using (var sha = SHA256.Create())
            return ManifestHeader + Convert.ToBase64String(sha.ComputeHash(Utf8.GetBytes(string.Join("\n", paths))));
    }

    // A checksum detects damaged or truncated metadata. The small installed uninstaller
    // also has its own immutable list, independent of the on-disk user-writable manifest.
    static void ValidateOwnership(HashSet<string> files, bool requirePayload)
    {
#if UNINSTALLER
        var allowed = new HashSet<string>(new[] { @"__UNINSTALL_PATHS__" }, Names);
        if (!files.SetEquals(allowed)) throw new IOException("清单与本版本应用文件不符，已停止卸载。请重新运行安装包修复。");
#else
        if (requirePayload)
        {
            using (var zip = OpenPayload())
                if (!files.IsSubsetOf(Payload(zip).Keys)) throw new IOException("清单包含未知文件，请使用与安装版本一致的卸载程序。");
        }
#endif
    }

    static HashSet<string> InstalledFiles(string target, bool uninstall)
    {
        var files = new HashSet<string>(Names);
        if (!CheckFile(target, Marker))
        {
            if (uninstall) throw new IOException("未找到 ZiAgent 安装标记，已停止卸载。");
            using (var entries = Directory.EnumerateFileSystemEntries(target).GetEnumerator())
                if (entries.MoveNext()) throw new IOException("该文件夹已有其他文件。请选择空文件夹或原 ZiAgent 安装目录，避免覆盖用户文件。");
            return files;
        }
        string marker = File.ReadAllText(Path.Combine(target, Marker), Utf8);
        if (!marker.Contains("\"version\"") || !marker.Contains("\"installed_at\""))
            throw new IOException("安装标记损坏，已停止操作。请检查安装目录。");
        if (CheckFile(target, Manifest))
        {
            var lines = new List<string>(File.ReadAllLines(Path.Combine(target, Manifest), Utf8));
            bool checksummed = lines.Count != 0 && lines[0].StartsWith(ManifestHeader, StringComparison.Ordinal);
            if (checksummed)
            {
                string checksum = lines[0];
                lines.RemoveAt(0);
                if (checksum != ManifestChecksum(lines)) throw new IOException("安装清单校验失败，已停止操作以保护用户文件。");
            }
            else if (marker.Contains("\"manifest\":2")) throw new IOException("安装清单缺少校验信息，已停止操作。");
            foreach (string line in lines) if (line.Length != 0) files.Add(Relative(line));
            if (!files.Contains(DefaultExe)) throw new IOException("安装清单不完整，已停止操作。");
            ValidateOwnership(files, uninstall || !checksummed);
        }
        else
        {
            // Original Setup wrote only a marker. Recover known paths from this installer's
            // payload, never by enumerating the installation or guessing at user directories.
            if (marker.Contains("\"manifest\"") || !CheckFile(target, DefaultExe))
                throw new IOException("安装清单缺失，已停止操作以保护用户文件。");
            using (var zip = OpenPayload())
                foreach (string rel in Payload(zip).Keys)
                    if (!Names.Equals(rel, Uninstaller) && CheckFile(target, rel)) files.Add(rel);
        }
        return files;
    }

    static void CheckAvailable(string target, string rel)
    {
        if (!CheckFile(target, rel)) return;
        try { using (File.Open(Path.Combine(target, rel), FileMode.Open, FileAccess.ReadWrite, FileShare.None)) { } }
        catch (IOException ex) { throw new IOException("请先关闭 ZiAgent Desktop 及后台服务，解除文件占用后重试：" + rel, ex); }
    }

    static void WriteMetadata(string target, string name, IEnumerable<string> lines)
    {
        string path = Path.Combine(target, name);
        string tmp = Path.Combine(target, Path.GetRandomFileName());
        try
        {
            var content = new List<string>(lines);
            if (name == Manifest) content.Insert(0, ManifestChecksum(content));
            File.WriteAllLines(tmp, content, Utf8);
            if (CheckFile(target, name)) File.Replace(tmp, path, null);
            else File.Move(tmp, path);
        }
        finally { File.Delete(tmp); }
    }

    // Only prune empty parents of named application files, deepest first. Do not walk
    // unknown children (including empty user directories) or ever delete recursively.
    static void RemoveFiles(string target, IEnumerable<string> files)
    {
        var parents = new HashSet<string>(Names);
        foreach (string rel in files)
        {
            if (CheckFile(target, rel)) File.Delete(Path.Combine(target, rel));
            for (string parent = Path.GetDirectoryName(rel); !string.IsNullOrEmpty(parent); parent = Path.GetDirectoryName(parent))
                parents.Add(parent);
        }
        var ordered = new List<string>(parents);
        ordered.Sort((a, b) => b.Length.CompareTo(a.Length));
        foreach (string parent in ordered)
        {
            if (!CheckFile(target, parent, true)) continue;
            try { Directory.Delete(Path.Combine(target, parent), false); }
            catch (IOException) { } // Nonempty or already gone.
            catch (UnauthorizedAccessException) { }
        }
    }

    static void CreateShortcut(string lnkPath, string exePath, string workingDir)
    {
        Type shellType = Type.GetTypeFromProgID("WScript.Shell", true);
        object shell = Activator.CreateInstance(shellType);
        object sc = shellType.InvokeMember("CreateShortcut", BindingFlags.InvokeMethod, null, shell, new object[] { lnkPath });
        Type scType = sc.GetType();
        scType.InvokeMember("TargetPath", BindingFlags.SetProperty, null, sc, new object[] { exePath });
        scType.InvokeMember("WorkingDirectory", BindingFlags.SetProperty, null, sc, new object[] { workingDir });
        scType.InvokeMember("IconLocation", BindingFlags.SetProperty, null, sc, new object[] { exePath + ",0" });
        scType.InvokeMember("Description", BindingFlags.SetProperty, null, sc, new object[] { AppName });
        scType.InvokeMember("Save", BindingFlags.InvokeMethod, null, sc, null);
    }

    public static string Install(string dir, bool noLaunch, Action<string, int> progress, bool noShortcuts)
    {
        string target = Target(dir);
        Directory.CreateDirectory(target);
        using (var zip = OpenPayload())
        {
            var entries = Payload(zip);
            if (!noShortcuts && !entries.ContainsKey(Uninstaller)) throw new IOException("安装包缺少独立卸载程序，请重新下载。");
            var previous = InstalledFiles(target, false);
            foreach (string rel in entries.Keys)
                if (CheckFile(target, rel) && !previous.Contains(rel)) throw new IOException("与用户文件重名，未覆盖：" + rel);
            foreach (string rel in previous) CheckAvailable(target, rel);
            CheckAvailable(target, Marker);
            CheckAvailable(target, Manifest);

            // Record the union before copying. If an upgrade is interrupted, rerunning
            // the installer can reconcile both old and newly copied files.
            var owned = new HashSet<string>(previous, Names);
            owned.UnionWith(entries.Keys);
            WriteMetadata(target, Manifest, owned);
            try
            {
                WriteMetadata(target, Marker, new[] { "{\"version\":\"" + Version + "\",\"manifest\":2,\"installed_at\":\"" + DateTime.Now.ToString("o") + "\"}" });
            }
            catch
            {
                if (previous.Count == 0) File.Delete(Path.Combine(target, Manifest));
                throw;
            }
            int done = 0;
            foreach (var item in entries)
            {
                string path = Path.Combine(target, item.Key);
                bool exists = CheckFile(target, item.Key);
                Directory.CreateDirectory(Path.GetDirectoryName(path));
                string tmp = Path.Combine(target, Path.GetRandomFileName());
                try
                {
                    item.Value.ExtractToFile(tmp);
                    if (exists && previous.Contains(item.Key)) File.Replace(tmp, path, null);
                    else File.Move(tmp, path);
                }
                finally { File.Delete(tmp); }
                done++;
                if (progress != null) progress(item.Key, (int)(done * 95L / entries.Count));
            }
            previous.ExceptWith(entries.Keys);
            if (previous.Count != 0)
            {
                RemoveFiles(target, previous);
                WriteMetadata(target, Manifest, entries.Keys);
            }
        }

        string exe = Path.Combine(target, DefaultExe);
        var warnings = new List<string>();
        if (!noShortcuts)
        {
            try
            {
                using (var k = Microsoft.Win32.Registry.CurrentUser.CreateSubKey(UninstallKey))
                {
                    k.SetValue("DisplayName", AppName);
                    k.SetValue("DisplayVersion", Version);
                    k.SetValue("InstallLocation", target);
                    k.SetValue("DisplayIcon", exe);
                    k.SetValue("UninstallString", "\"" + Path.Combine(target, Uninstaller) + "\" --uninstall");
                    k.SetValue("NoModify", 1, Microsoft.Win32.RegistryValueKind.DWord);
                    k.SetValue("NoRepair", 1, Microsoft.Win32.RegistryValueKind.DWord);
                }
            }
            catch (Exception ex) { warnings.Add("未能完成卸载注册：" + ex.Message); }
            foreach (var folder in new[] { Environment.SpecialFolder.DesktopDirectory, Environment.SpecialFolder.Programs })
            {
                try
                {
                    var path = Environment.GetFolderPath(folder, Environment.SpecialFolderOption.Create);
                    if (string.IsNullOrEmpty(path)) throw new IOException("系统未提供此文件夹。");
                    CreateShortcut(Path.Combine(path, folder == Environment.SpecialFolder.Programs ? "ZiAgent Desktop.lnk" : "ZiAgent.lnk"), exe, target);
                }
                catch (Exception ex) { warnings.Add("未能创建快捷方式（" + folder + "）：" + ex.Message); }
            }
        }
        if (!noLaunch)
        {
            try
            {
                var psi = new ProcessStartInfo(exe) { WorkingDirectory = Environment.GetFolderPath(Environment.SpecialFolder.UserProfile), UseShellExecute = true };
                using (var process = Process.Start(psi))
                {
                    if (process == null) throw new IOException("系统未能启动应用。");
                    if (process.WaitForExit(1000) && process.ExitCode != 0)
                        throw new IOException("启动失败（0x" + process.ExitCode.ToString("X8") + "）。请检查安全软件隔离记录并重新安装完整安装包；若仍缺少运行库，请安装微软 Visual C++ x64 运行库。");
                }
            }
            catch (Exception ex) { warnings.Add("未能启动 ZiAgent Desktop：" + ex.Message); }
        }
        return warnings.Count == 0 ? null : "安装已完成，但仍有以下问题：\n" + string.Join("\n", warnings) + "\n可手动启动：" + exe;
    }

    // Windows locks a running executable. Rename just that image to a fresh name and
    // let the OS helper remove it after exit. Neither a user path nor command-line input
    // is interpolated into the command, and a quick reinstall cannot lose its new exe.
    static string RemoveRunningUninstaller(string target)
    {
        string path = Path.Combine(target, Uninstaller);
        string pending = Path.Combine(target, ".ziagent-" + Guid.NewGuid().ToString("N") + ".tmp");
        string shell = Path.Combine(Environment.SystemDirectory, @"WindowsPowerShell\v1.0\powershell.exe");
        var psi = new ProcessStartInfo(shell, "-NoProfile -NonInteractive -Command \"" +
            "$ErrorActionPreference='Stop'; Wait-Process -Id $env:ZIAGENT_SETUP_PID -ErrorAction SilentlyContinue; " +
            "$file=$env:ZIAGENT_SETUP_PENDING; $p=$file; " +
            "while ($p) { if ([IO.File]::GetAttributes($p) -band [IO.FileAttributes]::ReparsePoint) { exit 1 }; $p=[IO.Path]::GetDirectoryName($p) }; " +
            "[IO.File]::Delete($file); " +
            "try { [IO.Directory]::Delete([IO.Path]::GetDirectoryName($env:ZIAGENT_SETUP_PENDING),$false) } catch {}\"")
            { UseShellExecute = false, CreateNoWindow = true, WorkingDirectory = Environment.SystemDirectory };
        psi.EnvironmentVariables["ZIAGENT_SETUP_PID"] = Process.GetCurrentProcess().Id.ToString();
        psi.EnvironmentVariables["ZIAGENT_SETUP_PENDING"] = pending;
        File.Move(path, pending);
        try { using (Process.Start(psi)) { } }
        catch { File.Move(pending, path); throw; }
        return pending;
    }

    public static void Uninstall(string dir, bool silent, bool noShortcuts)
    {
        string target = Target(dir);
        if (!Directory.Exists(target)) return;
        var files = InstalledFiles(target, true);
        string originalMarker = File.ReadAllText(Path.Combine(target, Marker), Utf8);
        bool self = Names.Equals(Assembly.GetExecutingAssembly().Location, Path.Combine(target, Uninstaller));
        if (self && !files.Remove(Uninstaller)) throw new IOException("卸载程序未登记在安装清单中。");
        CheckAvailable(target, Marker);
        CheckAvailable(target, Manifest);
        foreach (string rel in files) CheckAvailable(target, rel);
        // Keep both metadata files until every payload delete succeeds. Upgrade legacy
        // records first, so a partial delete (even of the exe) also remains retryable.
        if (!CheckFile(target, Manifest)) WriteMetadata(target, Manifest, files);
        RemoveFiles(target, files);
        bool registeredHere = false;
        if (!noShortcuts)
        {
            // A newer install at another location may now own the shared shortcuts.
            string registered;
            using (var key = Microsoft.Win32.Registry.CurrentUser.OpenSubKey(UninstallKey))
                registered = key == null ? null : key.GetValue("InstallLocation") as string;
            if (registered != null && Names.Equals(registered.TrimEnd('\\', '/'), target))
            {
                File.Delete(Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.DesktopDirectory), "ZiAgent.lnk"));
                File.Delete(Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.Programs), "ZiAgent Desktop.lnk"));
                registeredHere = true;
            }
        }
        // If cleanup fails after scheduling self-removal, restore the original name
        // before this process exits. The helper only ever deletes the random name.
        string pending = null;
        if (self)
        {
            files.Add(Uninstaller);
            pending = RemoveRunningUninstaller(target);
        }
        try
        {
            File.Delete(Path.Combine(target, Manifest));
            try { File.Delete(Path.Combine(target, Marker)); }
            catch { WriteMetadata(target, Manifest, files); throw; }
            if (registeredHere) Microsoft.Win32.Registry.CurrentUser.DeleteSubKeyTree(UninstallKey, false);
        }
        catch
        {
            if (pending != null) File.Move(pending, Path.Combine(target, Uninstaller));
            if (!CheckFile(target, Marker))
            {
                WriteMetadata(target, Manifest, files);
                WriteMetadata(target, Marker, new[] { originalMarker });
            }
            throw;
        }
        try { Directory.Delete(target, false); } catch (IOException) { } catch (UnauthorizedAccessException) { }
        if (!silent) MessageBox.Show("ZiAgent Desktop 已卸载。工作区、会话和设置均已保留。", AppName + " Setup");
    }
}

class SetupForm : Form
{
    readonly TextBox dirBox = new TextBox();
    readonly Button browse = new Button();
    readonly Button install = new Button();
    readonly Button cancel = new Button();
    readonly ProgressBar bar = new ProgressBar();
    readonly Label status = new Label();
    readonly CheckBox launchCheck = new CheckBox();
    readonly bool noShortcuts;
    bool installing;
    public int ExitCode = 1;

    public SetupForm(string defaultDir, bool noLaunch, bool noShortcuts)
    {
        this.noShortcuts = noShortcuts;
        Text = "ZiAgent Desktop " + "__VERSION__" + " Setup";
        ClientSize = new Size(560, 280);
        StartPosition = FormStartPosition.CenterScreen;
        FormBorderStyle = FormBorderStyle.FixedDialog;
        MaximizeBox = false; MinimizeBox = true;
        Font = new Font("Microsoft YaHei UI", 9f);
        Controls.Add(new Label { Text = "安装 ZiAgent Desktop", Left = 20, Top = 18, AutoSize = true, Font = new Font("Microsoft YaHei UI", 14f, FontStyle.Bold) });
        Controls.Add(new Label { Text = "新安装请选择空文件夹；升级请先退出应用并选择原安装目录。\n工作区和 ~/.ziagent 中的会话与设置将在升级、卸载时保留。", Left = 20, Top = 58, Width = 520, Height = 40 });
        Controls.Add(new Label { Text = "安装文件夹：", Left = 20, Top = 104, AutoSize = true });
        dirBox.Left = 20; dirBox.Top = 126; dirBox.Width = 430; dirBox.Text = defaultDir; Controls.Add(dirBox);
        browse.Left = 456; browse.Top = 124; browse.Width = 84; browse.Text = "浏览…";
        browse.Click += (s, e) => { using (var d = new FolderBrowserDialog()) { d.SelectedPath = dirBox.Text; if (d.ShowDialog(this) == DialogResult.OK) dirBox.Text = d.SelectedPath; } };
        Controls.Add(browse);
        bar.Left = 20; bar.Top = 170; bar.Width = 520; bar.Height = 20; bar.Style = ProgressBarStyle.Continuous; Controls.Add(bar);
        status.Left = 20; status.Top = 196; status.Width = 520; status.Height = 20; status.AutoEllipsis = true; status.Text = "就绪"; Controls.Add(status);
        launchCheck.Left = 20; launchCheck.Top = 222; launchCheck.Text = "安装完成后启动 ZiAgent"; launchCheck.Checked = !noLaunch; launchCheck.AutoSize = true; Controls.Add(launchCheck);
        install.Left = 372; install.Top = 240; install.Width = 80; install.Height = 28; install.Text = "安装"; Controls.Add(install);
        cancel.Left = 460; cancel.Top = 240; cancel.Width = 80; cancel.Height = 28; cancel.Text = "取消"; Controls.Add(cancel);
        install.Click += (s, e) => DoInstall();
        cancel.Click += (s, e) => Close();
        FormClosing += (s, e) => { if (installing) { e.Cancel = true; status.Text = "正在安装，请等待完成后再关闭窗口。"; } };
    }

    void SetInstalling(bool busy)
    {
        installing = busy;
        install.Enabled = browse.Enabled = dirBox.Enabled = launchCheck.Enabled = cancel.Enabled = !busy;
    }

    void DoInstall()
    {
        string target = dirBox.Text.Trim();
        bool noLaunch = !launchCheck.Checked;
        if (target.Length == 0) { MessageBox.Show(this, "请先填写安装文件夹。", "ZiAgent Setup"); return; }
        SetInstalling(true);
        bar.Value = 0;
        status.Text = "正在检查安装目录…";
        var th = new Thread(() =>
        {
            try
            {
                string warning = SetupProgram.Install(target, noLaunch, (name, pct) =>
                {
                    BeginInvoke((Action)(() => { bar.Value = pct; status.Text = pct == 95 ? "正在完成安装…" : "正在复制：" + name; }));
                }, noShortcuts);
                BeginInvoke((Action)(() =>
                {
                    SetInstalling(false);
                    ExitCode = 0;
                    bar.Value = 100; status.Text = "安装完成。";
                    MessageBox.Show(this, warning ?? "ZiAgent Desktop 已安装到：\n" + target + (noShortcuts ? "" : "\n\n桌面与开始菜单已创建快捷方式。"),
                        "ZiAgent Setup", MessageBoxButtons.OK, warning == null ? MessageBoxIcon.Information : MessageBoxIcon.Warning);
                    Close();
                }));
            }
            catch (Exception ex)
            {
                BeginInvoke((Action)(() =>
                {
                    SetInstalling(false);
                    bar.Value = 0; status.Text = "安装未完成，请处理以下问题后重试。";
                    install.Text = "重试";
                    MessageBox.Show(this, ex.Message + "\n\n安装目录：" + target, "ZiAgent 安装未完成", MessageBoxButtons.OK, MessageBoxIcon.Error);
                }));
            }
        });
        th.SetApartmentState(ApartmentState.STA);
        th.Start();
    }
}
