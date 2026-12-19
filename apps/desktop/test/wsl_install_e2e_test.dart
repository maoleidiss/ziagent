import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:ziagent_desktop/protocol/ipc_client.dart';
import 'package:ziagent_desktop/protocol/wsl_backend_installer.dart';

/// 本机 WSL 全流程实测（默认跳过）：设置 ZIAGENT_WSL_E2E=1 且
/// ZIAGENT_WSL_BACKEND_DIR 指向发行包目录后运行。
/// 流程：备份并移走发行版内现有二进制 -> 探针确认未就绪 -> 一键安装 ->
/// 探针确认就绪 -> 桥接连接并列会话 -> （systemd 可用时）启用常驻并复核。
void main() {
  final enabled = Platform.environment['ZIAGENT_WSL_E2E'] == '1';
  test(
    'E2E: one-click install linux daemon into default WSL distro and bridge-connect',
    () async {
      final backends = await DaemonDiscovery.discoverBackends();
      final wsl = backends.where((b) => b.isWsl).toList();
      expect(wsl, isNotEmpty, reason: 'no WSL distro discovered');
      final profile = wsl.firstWhere((b) => b.isDefaultWsl, orElse: () => wsl.first);
      final probe0 = await DaemonDiscovery.probeWslDistro(profile.distro!);
      final home = probe0.home;
      expect(home, isNotEmpty, reason: 'guest home not probed');

      final binUnc = ZiBackendPath.toWindowsUnc('$home/.ziagent/bin/ziagent-daemon', wslDistro: profile.distro);
      expect(binUnc, isNotNull);
      final binFile = File(binUnc!);
      final cfgFile = File(ZiBackendPath.toWindowsUnc('$home/.ziagent/config.json', wslDistro: profile.distro)!);
      final cfgBefore = await cfgFile.exists() ? await cfgFile.readAsBytes() : null;

      File? backup;
      if (await binFile.exists()) {
        backup = File('${binFile.path}.e2e-backup');
        if (await backup.exists()) await backup.delete();
        await binFile.rename(backup.path);
      }
      try {
        final probe2 = await DaemonDiscovery.probeWslDistro(profile.distro!);
        expect(probe2.ready, isFalse, reason: 'binary removal did not take effect');

        final fresh = ZiBackendProfile(
          id: profile.id,
          kind: profile.kind,
          distro: profile.distro,
          isDefaultWsl: profile.isDefaultWsl,
          wslState: profile.wslState,
          wslVersion: profile.wslVersion,
          daemonReady: false,
          daemonBin: null,
          remoteHome: probe2.home,
          arch: probe2.arch,
          osLabel: probe2.osLabel,
          glibcVersion: probe2.glibcVersion,
          systemdReady: probe2.systemdReady,
          systemdService: probe2.systemdService,
          unsupportedReason: probe2.unsupportedReason,
        );
        final r = await WslBackendInstaller.installToDistro(fresh);
        expect(r.ok, isTrue, reason: r.message);

        final probe3 = await DaemonDiscovery.probeWslDistro(profile.distro!);
        expect(probe3.ready, isTrue);
        expect(probe3.arch, anyOf('x86_64', 'aarch64'));

        if (cfgBefore != null) {
          final cfgAfter = await cfgFile.readAsBytes();
          expect(cfgAfter, equals(cfgBefore), reason: 'guest config must never be overwritten');
        }

        final client = await ZiIpcClient.connectWslStdio(distro: profile.distro!);
        final cat = await client.listSessions();
        expect(cat.open.length + cat.saved.length, greaterThanOrEqualTo(0));
        await client.close();

        if (probe3.systemdReady) {
          final rs = await WslBackendInstaller.enableSystemdService(fresh);
          expect(rs.ok, isTrue, reason: rs.message);
          final probe4 = await DaemonDiscovery.probeWslDistro(profile.distro!);
          expect(probe4.systemdService, 'enabled');
        }
      } finally {
        if (!await binFile.exists() && backup != null && await backup.exists()) {
          await backup.rename(binFile.path);
        }
      }
    },
    timeout: const Timeout(Duration(minutes: 5)),
    skip: enabled ? false : 'set ZIAGENT_WSL_E2E=1 to run',
  );
}
