using System;
using System.Diagnostics;
using System.Drawing;
using System.IO;
using System.IO.Compression;
using System.Reflection;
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
            if (uninstall) { Uninstall(dir, silent, noShortcuts); return 0; }
            if (silent) { Install(dir ?? Expand(DefaultDir), noLaunch, null, noShortcuts); return 0; }
        }
        catch (Exception ex)
        {
            if (silent) { Console.Error.WriteLine(ex.Message); return 1; }
            MessageBox.Show(ex.Message, AppName + " Setup", MessageBoxButtons.OK, MessageBoxIcon.Error);
            return 1;
        }
        Application.EnableVisualStyles();
        Application.SetCompatibleTextRenderingDefault(false);
        using (var form = new SetupForm(dir ?? Expand(DefaultDir), noLaunch)) { Application.Run(form); return form.ExitCode; }
    }

    static string Expand(string path) { return Environment.ExpandEnvironmentVariables(path ?? ""); }

    static bool IsSameOrUnder(string path, string root)
    {
        string p = Path.GetFullPath(path).TrimEnd('\\', '/');
        string r = Path.GetFullPath(root).TrimEnd('\\', '/');
        return p.Equals(r, StringComparison.OrdinalIgnoreCase) || p.StartsWith(r + Path.DirectorySeparatorChar, StringComparison.OrdinalIgnoreCase);
    }

    static void CreateShortcut(string lnkPath, string exePath, string workingDir)
    {
        if (!File.Exists(exePath)) return;
        Type shellType = Type.GetTypeFromProgID("WScript.Shell");
        if (shellType == null) return;
        object shell = Activator.CreateInstance(shellType);
        try
        {
            object sc = shellType.InvokeMember("CreateShortcut", BindingFlags.InvokeMethod, null, shell, new object[] { lnkPath });
            Type scType = sc.GetType();
            scType.InvokeMember("TargetPath", BindingFlags.SetProperty, null, sc, new object[] { exePath });
            scType.InvokeMember("WorkingDirectory", BindingFlags.SetProperty, null, sc, new object[] { workingDir });
            scType.InvokeMember("IconLocation", BindingFlags.SetProperty, null, sc, new object[] { exePath + ",0" });
            scType.InvokeMember("Description", BindingFlags.SetProperty, null, sc, new object[] { AppName });
            scType.InvokeMember("Save", BindingFlags.InvokeMethod, null, sc, null);
        }
        catch { }
    }

    public static void Install(string targetDir, bool noLaunch, Action<string, int> progress, bool noShortcuts = false)
    {
        if (string.IsNullOrWhiteSpace(targetDir)) throw new Exception("Install folder is empty.");
        targetDir = Path.GetFullPath(Expand(targetDir));
        string home = Environment.GetFolderPath(Environment.SpecialFolder.UserProfile).TrimEnd('\\', '/');
        string userData = Path.Combine(home, ".ziagent");
        if (IsSameOrUnder(targetDir, userData) || IsSameOrUnder(userData, targetDir))
            throw new Exception("Choose a folder outside " + userData + ": that folder stores user data and is never touched.");

        foreach (var name in new[] { "ziagent_desktop", "ziagent-daemon", "ziagent-doctor" })
        {
            foreach (var p in Process.GetProcessesByName(name))
            {
                try
                {
                    string path = p.MainModule.FileName;
                    if (Path.GetDirectoryName(path).TrimEnd('\\', '/').Equals(targetDir.TrimEnd('\\', '/'), StringComparison.OrdinalIgnoreCase))
                    { p.Kill(); p.WaitForExit(5000); }
                }
                catch { }
            }
        }

        Directory.CreateDirectory(targetDir);
        Assembly asm = Assembly.GetExecutingAssembly();
        using (Stream res = asm.GetManifestResourceStream(PayloadResource))
        {
            if (res == null) throw new Exception("Installer payload is missing.");
            string tmpZip = Path.Combine(Path.GetTempPath(), "ziagent-setup-" + Guid.NewGuid().ToString("N") + ".zip");
            try
            {
                using (FileStream fs = File.Create(tmpZip)) res.CopyTo(fs);
                using (ZipArchive zip = ZipFile.OpenRead(tmpZip))
                {
                    int total = zip.Entries.Count; int done = 0;
                    foreach (ZipArchiveEntry e in zip.Entries)
                    {
                        if (string.IsNullOrEmpty(e.Name)) continue;
                        string fullDest = Path.GetFullPath(Path.Combine(targetDir, e.FullName.Replace('/', Path.DirectorySeparatorChar)));
                        if (!IsSameOrUnder(fullDest, targetDir)) throw new Exception("Entry escapes install folder: " + e.FullName);
                        Directory.CreateDirectory(Path.GetDirectoryName(fullDest));
                        e.ExtractToFile(fullDest, true);
                        done++;
                        if (progress != null) progress(e.FullName, total == 0 ? 100 : (int)(done * 100L / total));
                    }
                }
            }
            finally { try { File.Delete(tmpZip); } catch { } }
        }

        string exe = Path.Combine(targetDir, DefaultExe);
        if (!noShortcuts)
        {
            CreateShortcut(Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.DesktopDirectory), "ZiAgent.lnk"), exe, targetDir);
            CreateShortcut(Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.Programs), "ZiAgent Desktop.lnk"), exe, targetDir);
        }

        string key = "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\" + AppId;
        if (!noShortcuts)
        {
            using (var k = Microsoft.Win32.Registry.CurrentUser.CreateSubKey(key))
            {
                k.SetValue("DisplayName", AppName);
                k.SetValue("DisplayVersion", Version);
                k.SetValue("InstallLocation", targetDir);
                k.SetValue("DisplayIcon", exe);
                k.SetValue("UninstallString", "\"" + Assembly.GetExecutingAssembly().Location + "\" --uninstall --dir=\"" + targetDir + "\"");
                k.SetValue("NoModify", 1, Microsoft.Win32.RegistryValueKind.DWord);
                k.SetValue("NoRepair", 1, Microsoft.Win32.RegistryValueKind.DWord);
            }
        }
        File.WriteAllText(Path.Combine(targetDir, ".ziagent-setup.json"),
            "{\"version\":\"" + Version + "\",\"installed_at\":\"" + DateTime.Now.ToString("o") + "\"}", new UTF8Encoding(false));

        if (!noLaunch && File.Exists(exe))
        {
            var psi = new ProcessStartInfo(exe) { WorkingDirectory = Environment.GetFolderPath(Environment.SpecialFolder.UserProfile), UseShellExecute = true };
            Process.Start(psi);
        }
    }

    public static void Uninstall(string dir, bool silent, bool noShortcuts = false)
    {
        string targetDir = Path.GetFullPath(Expand(dir ?? ""));
        if (!Directory.Exists(targetDir)) return;
        if (!File.Exists(Path.Combine(targetDir, ".ziagent-setup.json")))
            throw new Exception("Refusing to uninstall: " + targetDir + " was not installed by ZiAgent Setup.");
        try { Directory.Delete(targetDir, true); } catch { }
        if (!noShortcuts)
        {
            foreach (var lnk in new[] {
                Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.DesktopDirectory), "ZiAgent.lnk"),
                Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.Programs), "ZiAgent Desktop.lnk") })
            { try { if (File.Exists(lnk)) File.Delete(lnk); } catch { } }
            try { Microsoft.Win32.Registry.CurrentUser.DeleteSubKeyTree("Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\" + AppId, false); } catch { }
        }
        if (!silent) MessageBox.Show("ZiAgent Desktop was removed. Your sessions and settings in ~/.ziagent were left untouched.", AppName + " Setup");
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
    public int ExitCode = 0;

    public SetupForm(string defaultDir, bool noLaunch)
    {
        Text = "ZiAgent Desktop " + "__VERSION__" + " Setup";
        ClientSize = new Size(560, 280);
        StartPosition = FormStartPosition.CenterScreen;
        FormBorderStyle = FormBorderStyle.FixedDialog;
        MaximizeBox = false; MinimizeBox = true;
        Font = new Font("Microsoft YaHei UI", 9f);
        Controls.Add(new Label { Text = "安装 ZiAgent Desktop", Left = 20, Top = 18, AutoSize = true, Font = new Font("Microsoft YaHei UI", 14f, FontStyle.Bold) });
        Controls.Add(new Label { Text = "选择安装文件夹，点击安装。会话与模型配置保存在 ~/.ziagent，不会被打包、复制或卸载删除。", Left = 20, Top = 58, Width = 520, Height = 34 });
        Controls.Add(new Label { Text = "安装文件夹：", Left = 20, Top = 104, AutoSize = true });
        dirBox.Left = 20; dirBox.Top = 126; dirBox.Width = 430; dirBox.Text = defaultDir; Controls.Add(dirBox);
        browse.Left = 456; browse.Top = 124; browse.Width = 84; browse.Text = "浏览…";
        browse.Click += (s, e) => { using (var d = new FolderBrowserDialog()) { d.SelectedPath = dirBox.Text; if (d.ShowDialog(this) == DialogResult.OK) dirBox.Text = d.SelectedPath; } };
        Controls.Add(browse);
        bar.Left = 20; bar.Top = 170; bar.Width = 520; bar.Height = 20; bar.Style = ProgressBarStyle.Continuous; Controls.Add(bar);
        status.Left = 20; status.Top = 196; status.Width = 520; status.Height = 20; status.Text = "就绪"; Controls.Add(status);
        launchCheck.Left = 20; launchCheck.Top = 222; launchCheck.Text = "安装完成后启动 ZiAgent"; launchCheck.Checked = !noLaunch; launchCheck.AutoSize = true; Controls.Add(launchCheck);
        install.Left = 372; install.Top = 240; install.Width = 80; install.Height = 28; install.Text = "安装"; Controls.Add(install);
        cancel.Left = 460; cancel.Top = 240; cancel.Width = 80; cancel.Height = 28; cancel.Text = "取消"; Controls.Add(cancel);
        install.Click += (s, e) => DoInstall();
        cancel.Click += (s, e) => Close();
    }

    void DoInstall()
    {
        string target = dirBox.Text.Trim();
        if (target.Length == 0) { MessageBox.Show("请先填写安装文件夹。", "ZiAgent Setup"); return; }
        install.Enabled = false; browse.Enabled = false; dirBox.Enabled = false;
        status.Text = "正在安装…";
        var th = new Thread(() =>
        {
            try
            {
                SetupProgram.Install(target, !launchCheck.Checked, (name, pct) =>
                {
                    try { BeginInvoke((Action)(() => { bar.Value = Math.Max(0, Math.Min(100, pct)); status.Text = "正在复制：" + name; })); } catch { }
                });
                BeginInvoke((Action)(() =>
                {
                    bar.Value = 100; status.Text = "安装完成。";
                    MessageBox.Show(this, "ZiAgent Desktop 已安装到：\n" + target + "\n\n桌面与开始菜单已创建快捷方式。", "ZiAgent Setup");
                    Close();
                }));
            }
            catch (Exception ex)
            {
                ExitCode = 1;
                try { BeginInvoke((Action)(() => { status.Text = "安装失败"; MessageBox.Show(this, ex.Message, "ZiAgent Setup", MessageBoxButtons.OK, MessageBoxIcon.Error); install.Enabled = true; browse.Enabled = true; dirBox.Enabled = true; })); } catch { }
            }
        });
        th.SetApartmentState(ApartmentState.STA);
        th.IsBackground = true;
        th.Start();
    }
}
