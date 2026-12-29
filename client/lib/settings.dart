import 'package:file_selector/file_selector.dart';
import 'package:material_ui/material_ui.dart';
import 'package:flutter/services.dart';
import 'session.dart';
import 'records.dart';

class Settings extends StatelessWidget {
  const Settings(this.s, {super.key});
  final Session s;

  Future<void> edit(BuildContext context, {Data? device}) async {
    String name = device == null ? s.local['name'] : device['alias'] ?? '';
    final value = await showDialog<String>(
      context: context,
      builder: (c) => AlertDialog(
        title: Text(device == null ? '修改本机名称' : '修改设备备注'),
        content: TextFormField(
          initialValue: name,
          maxLength: 32,
          autofocus: true,
          onChanged: (v) => name = v,
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.pop(c),
            child: const Text('取消'),
          ),
          FilledButton(
            onPressed: () => Navigator.pop(c, name.trim()),
            child: const Text('保存'),
          ),
        ],
      ),
    );
    if (value != null) {
      if (device == null) {
        await s.change('name', {'name': value});
      } else {
        await s.change('alias', {'peerId': device['id'], 'alias': value});
      }
    }
  }

  Future<void> relay(BuildContext context) async {
    String url = s.relay['url'] ?? '', token = '';
    bool show = false, enabled = s.relay['enabled'] == true;
    final save = await showDialog<bool>(
      context: context,
      builder: (c) => StatefulBuilder(
        builder: (_, update) => AlertDialog(
          scrollable: true,
          title: const Text('中继连接'),
          content: Column(
            mainAxisSize: MainAxisSize.min,
            children: [
              SwitchListTile(
                contentPadding: EdgeInsets.zero,
                title: const Text('启用中继'),
                value: enabled,
                onChanged: (v) => update(() => enabled = v),
              ),
              TextFormField(
                initialValue: url,
                onChanged: (v) => url = v.trim(),
                decoration: const InputDecoration(
                  labelText: '服务器地址',
                  hintText: 'wss://',
                ),
              ),
              const SizedBox(height: 16),
              TextFormField(
                obscureText: !show,
                enableSuggestions: false,
                autocorrect: false,
                onChanged: (v) => token = v,
                decoration: InputDecoration(
                  labelText: '访问令牌',
                  hintText: s.relay['hasToken'] == true ? '留空保留已有令牌' : null,
                  suffixIcon: IconButton(
                    icon: Icon(show ? Icons.visibility_off : Icons.visibility),
                    onPressed: () => update(() => show = !show),
                  ),
                ),
              ),
              if (s.relay['error'] != null) Text(s.relay['error']),
            ],
          ),
          actions: [
            TextButton(
              onPressed: () => Navigator.pop(c),
              child: const Text('取消'),
            ),
            FilledButton(
              onPressed: () => Navigator.pop(c, true),
              child: const Text('保存'),
            ),
          ],
        ),
      ),
    );
    if (save == true) {
      await s.change('relay', {
        'enabled': enabled,
        'url': url,
        'token': token.isEmpty ? null : token,
      });
    }
  }

  Future<void> diagnostics(BuildContext context) async {
    final data = await s.call('diagnostics');
    if (!context.mounted) return;
    await showDialog<void>(
      context: context,
      builder: (c) => AlertDialog(
        scrollable: true,
        title: const Text('连接诊断'),
        content: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            for (final check in data['checks']) ...[
              Text(
                check['label'],
                style: Theme.of(context).textTheme.titleMedium,
              ),
              Text(check['detail']),
              if (check['guidance'] != null) Text(check['guidance']),
              const Divider(),
            ],
            Text(data['firewallGuidance']),
          ],
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.pop(c),
            child: const Text('关闭'),
          ),
        ],
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final fp = s.network['identityFingerprint'] as String? ?? '';
    return ListView(
      key: const PageStorageKey('settings'),
      padding: const EdgeInsets.only(bottom: 36),
      children: [
        Card(
          child: Column(
            children: [
              ListTile(
                leading: const Icon(Icons.devices),
                title: Text(s.local['name']),
                subtitle: const Text('本机名称'),
                trailing: const Icon(Icons.edit_outlined),
                onTap: () => s.run(() => edit(context)),
              ),
              ListTile(
                leading: const Icon(Icons.fingerprint),
                title: const Text('本机身份指纹'),
                subtitle: SelectableText(fp),
                trailing: IconButton(
                  tooltip: '复制指纹',
                  icon: const Icon(Icons.copy_rounded),
                  onPressed: fp.isEmpty
                      ? null
                      : () => s.run(() async {
                          await Clipboard.setData(ClipboardData(text: fp));
                          s.toast('指纹已复制');
                        }),
                ),
              ),
              ListTile(
                leading: const Icon(Icons.contrast),
                title: const Text('外观'),
                trailing: DropdownButton<ThemeMode>(
                  value: s.theme.value,
                  items: [
                    for (final e in {
                      ThemeMode.system: '跟随系统',
                      ThemeMode.light: '浅色',
                      ThemeMode.dark: '深色',
                    }.entries)
                      DropdownMenuItem(value: e.key, child: Text(e.value)),
                  ],
                  onChanged: (v) {
                    if (v != null) {
                      s.theme.value = v;
                      s.run(() => s.prefs.setString('theme', v.name));
                    }
                  },
                ),
              ),
            ],
          ),
        ),
        const SizedBox(height: 14),
        Card(
          child: Column(
            children: [
              ListTile(
                leading: const Icon(Icons.folder_outlined),
                title: const Text('接收位置'),
                subtitle: Text(s.directory['path']),
                trailing: desktop
                    ? PopupMenuButton<String>(
                        onSelected: (action) => s.run(() async {
                          String? path;
                          if (action == 'pick') {
                            path = await getDirectoryPath();
                            if (path == null) return;
                          }
                          await s.change('directory', {'path': path});
                        }),
                        itemBuilder: (_) => const [
                          PopupMenuItem(value: 'pick', child: Text('选择文件夹')),
                          PopupMenuItem(value: 'reset', child: Text('恢复默认')),
                        ],
                      )
                    : null,
              ),
              SwitchListTile(
                secondary: const Icon(Icons.content_paste),
                title: const Text('剪贴板同步'),
                subtitle: const Text('在前台与可信设备同步新复制的纯文本。'),
                value: s.clipboard['enabled'] == true,
                onChanged: (enabled) =>
                    s.run(() => s.change('clipboard', {'enabled': enabled})),
              ),
              ListTile(
                leading: const Icon(Icons.cloud_outlined),
                title: const Text('中继连接'),
                subtitle: Text(
                  s.relay['connected'] == true
                      ? '已连接'
                      : s.relay['enabled'] == true
                      ? '未连接'
                      : '已关闭',
                ),
                onTap: () => s.run(() => relay(context)),
              ),
              ListTile(
                leading: const Icon(Icons.monitor_heart_outlined),
                title: const Text('连接诊断'),
                onTap: () => s.run(() => diagnostics(context)),
              ),
            ],
          ),
        ),
        Padding(
          padding: const EdgeInsets.symmetric(vertical: 16),
          child: Text(
            '已配对设备  ·  ${s.trusted.length}',
            style: Theme.of(context).textTheme.titleMedium,
          ),
        ),
        Card(
          child: Column(
            children: [
              if (s.trusted.isEmpty) const ListTile(title: Text('尚未配对其他设备')),
              for (final d in s.trusted)
                ListTile(
                  leading: const Icon(Icons.verified_user_outlined),
                  title: Text(s.name(d)),
                  subtitle: Text(d['fingerprint']),
                  trailing: PopupMenuButton<String>(
                    onSelected: (v) => s.run(() async {
                      if (v == 'edit') {
                        await edit(context, device: d);
                      } else if (await confirm(
                        context,
                        '移除 ${s.name(d)}？',
                        '下次传输前，需要重新核对两台设备上的数字。',
                      )) {
                        await s.change('revoke', {'peerId': d['id']});
                      }
                    }),
                    itemBuilder: (_) => const [
                      PopupMenuItem(value: 'edit', child: Text('修改备注')),
                      PopupMenuItem(value: 'revoke', child: Text('移除信任')),
                    ],
                  ),
                ),
            ],
          ),
        ),
      ],
    );
  }
}
