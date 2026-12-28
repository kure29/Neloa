import 'package:file_selector/file_selector.dart';
import 'package:material_ui/material_ui.dart';
import 'session.dart';

IconData platformIcon(String platform) => switch (platform) {
  'android' || 'ios' => Icons.phone_iphone_rounded,
  'windows' => Icons.desktop_windows_outlined,
  _ => Icons.laptop_mac_rounded,
};

class Devices extends StatefulWidget {
  const Devices(this.s, this.onSend, {super.key});
  final Session s;
  final VoidCallback onSend;
  @override
  State<Devices> createState() => _DevicesState();
}

class _DevicesState extends State<Devices> {
  String? selected;
  String route = 'ask';
  bool pairing = false;

  Widget row(Data d) {
    final s = widget.s, id = d['id'] as String;
    final active = selected == id;
    final trusted = s.trust(id) != null;
    final color = Theme.of(context).colorScheme;
    return ListTile(
      selected: active,
      shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(14)),
      selectedTileColor: color.primaryContainer.withValues(alpha: .56),
      leading: CircleAvatar(
        backgroundColor: color.surfaceContainerHighest,
        child: Icon(platformIcon(d['platform'])),
      ),
      title: Text(s.name(d), maxLines: 1, overflow: TextOverflow.ellipsis),
      subtitle: ValueListenableBuilder(
        valueListenable: s.progress,
        builder: (_, tasks, _) {
          final task = tasks.values.where((t) => t['peerId'] == id).firstOrNull;
          return Text(
            task == null
                ? '${d['platform']}  ·  ${trusted ? '已配对' : '新设备'}'
                : '${stages[task['stage']]}  ${bytes(task['transferred'])}',
          );
        },
      ),
      trailing: Icon(
        active ? Icons.check_circle_rounded : Icons.chevron_right_rounded,
      ),
      onTap: () => setState(() {
        selected = active ? null : id;
        route = 'ask';
      }),
    );
  }

  Widget peers() {
    final s = widget.s;
    final known = s.peers.where((d) => s.trust(d['id']) != null);
    final fresh = s.peers.where((d) => s.trust(d['id']) == null);
    return Card(
      child: Padding(
        padding: const EdgeInsets.all(10),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            if (s.peers.isEmpty)
              Padding(
                padding: const EdgeInsets.symmetric(
                  vertical: 35,
                  horizontal: 12,
                ),
                child: Column(
                  children: [
                    Icon(
                      Icons.radar_rounded,
                      size: 56,
                      color: Theme.of(context).colorScheme.primary,
                    ),
                    const SizedBox(height: 14),
                    Text(
                      s.discovery['error'] ?? '正在查找附近的设备',
                      textAlign: TextAlign.center,
                      style: Theme.of(context).textTheme.titleMedium,
                    ),
                    const SizedBox(height: 6),
                    const Text(
                      '请在另一台设备上打开 Neloa，并允许访问本地网络。',
                      textAlign: TextAlign.center,
                    ),
                  ],
                ),
              ),
            for (final group in [('已配对', known), ('附近的新设备', fresh)])
              if (group.$2.isNotEmpty) ...[
                Padding(
                  padding: const EdgeInsets.fromLTRB(12, 12, 12, 6),
                  child: Text(
                    '${group.$1}  ·  ${group.$2.length}',
                    style: Theme.of(context).textTheme.labelLarge,
                  ),
                ),
                ...group.$2.map(row),
              ],
          ],
        ),
      ),
    );
  }

  Widget detail(Data d) {
    final s = widget.s, id = d['id'] as String;
    final trusted = s.trust(id);
    final chosen = trusted?['transportPreference'] ?? route;
    final enabled = <String, bool>{
      'lan': (d['addresses'] as List).isNotEmpty,
      'peerToPeer': d['peerToPeerAvailable'] == true,
      'bluetooth': d['bluetoothAvailable'] == true,
      'relay': d['relayAvailable'] == true,
    };
    final compatible =
        d['minProtocolVersion'] == 1 && d['protocolVersion'] >= 1;
    return Card(
      child: Padding(
        padding: const EdgeInsets.all(20),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Text(s.name(d), style: Theme.of(context).textTheme.titleLarge),
            const SizedBox(height: 5),
            Text(
              !compatible
                  ? '协议版本不兼容，请更新两端应用'
                  : trusted == null
                  ? '选择连接方式，核对两端的六位数字后配对。'
                  : '已配对  ·  端到端加密',
            ),
            if (compatible) ...[
              const SizedBox(height: 18),
              DropdownButtonFormField<String>(
                key: ValueKey((id, chosen)),
                initialValue: chosen,
                isExpanded: true,
                decoration: const InputDecoration(
                  labelText: '连接方式',
                  isDense: true,
                ),
                items: [
                  const DropdownMenuItem(
                    value: 'ask',
                    enabled: false,
                    child: Text('请选择连接方式'),
                  ),
                  for (final r in routes.entries)
                    DropdownMenuItem(
                      value: r.key,
                      enabled: enabled[r.key]!,
                      child: Text(
                        '${r.value}${enabled[r.key]! ? '' : '（不可用）'}',
                      ),
                    ),
                ],
                onChanged: pairing || s.busy
                    ? null
                    : (v) {
                        if (v == null) return;
                        if (trusted == null) {
                          setState(() => route = v);
                        } else {
                          s.run(
                            () => s.change('route', {'peerId': id, 'route': v}),
                          );
                        }
                      },
              ),
              if (trusted == null) ...[
                const SizedBox(height: 16),
                FilledButton.icon(
                  onPressed: enabled[chosen] != true || pairing
                      ? null
                      : () => s.run(() async {
                          setState(() => pairing = true);
                          try {
                            final request = await s.call('pair', {
                              'peerId': id,
                              'route': chosen,
                            });
                            s.enqueue(request);
                          } finally {
                            if (mounted) setState(() => pairing = false);
                          }
                        }),
                  icon: const Icon(Icons.link_rounded),
                  label: Text(pairing ? '连接中…' : '开始配对'),
                ),
              ] else if (chosen == 'lan')
                Align(
                  alignment: Alignment.centerRight,
                  child: TextButton.icon(
                    icon: const Icon(Icons.speed),
                    onPressed: () => s.run(() async {
                      s.toast('正在通过局域网测速…');
                      final rate = await s.call('speed', {'peerId': id});
                      s.toast('局域网发送速度  ${bytes(rate)}/s');
                    }),
                    label: const Text('局域网测速'),
                  ),
                ),
            ],
          ],
        ),
      ),
    );
  }

  Widget queue(Data? d) {
    final s = widget.s;
    final color = Theme.of(context).colorScheme;
    final canSend =
        d != null &&
        routes.containsKey(s.trust(d['id'])?['transportPreference']) &&
        d['protocolVersion'] >= 1 &&
        d['minProtocolVersion'] == 1;
    return Card(
      child: Padding(
        padding: const EdgeInsets.all(20),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Row(
              children: [
                Expanded(
                  child: Text(
                    '待发送  ·  ${s.files.length}',
                    style: Theme.of(context).textTheme.titleMedium,
                  ),
                ),
                if (s.files.isNotEmpty)
                  TextButton(
                    onPressed: s.busy ? null : () => setState(s.files.clear),
                    child: const Text('清空'),
                  ),
              ],
            ),
            const SizedBox(height: 12),
            Material(
              color: color.primary.withValues(alpha: .06),
              borderRadius: BorderRadius.circular(14),
              child: InkWell(
                borderRadius: BorderRadius.circular(14),
                onTap: s.busy
                    ? null
                    : () => s.run(
                        () async =>
                            s.addPaths((await openFiles()).map((f) => f.path)),
                      ),
                child: Padding(
                  padding: const EdgeInsets.all(22),
                  child: Column(
                    children: [
                      Icon(
                        Icons.upload_file_outlined,
                        size: 38,
                        color: color.primary,
                      ),
                      const SizedBox(height: 9),
                      Text(
                        desktop ? '拖入文件，或点击选择' : '选择文件',
                        style: TextStyle(
                          color: color.primary,
                          fontWeight: FontWeight.w600,
                        ),
                      ),
                    ],
                  ),
                ),
              ),
            ),
            if (desktop)
              TextButton.icon(
                onPressed: s.busy
                    ? null
                    : () => s.run(() async {
                        final path = await getDirectoryPath();
                        if (path != null) await s.addPaths([path]);
                      }),
                icon: const Icon(Icons.create_new_folder_outlined),
                label: const Text('添加文件夹'),
              ),
            if (s.files.any((f) => f['folder']))
              const Text('文件夹将打包成 ZIP，包含隐藏文件。'),
            for (final file in s.files)
              ListTile(
                contentPadding: EdgeInsets.zero,
                title: Text(
                  file['name'],
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                ),
                subtitle: Text(bytes(file['size'])),
                trailing: IconButton(
                  tooltip: '移除',
                  onPressed: s.busy
                      ? null
                      : () => setState(() => s.files.remove(file)),
                  icon: const Icon(Icons.close),
                ),
              ),
            const SizedBox(height: 14),
            FilledButton.icon(
              onPressed: !canSend || s.files.isEmpty || s.busy
                  ? null
                  : () => s.run(() async {
                      await s.send(d['id']);
                      if (mounted && s.files.isEmpty) widget.onSend();
                    }),
              icon: const Icon(Icons.lock_outline_rounded),
              label: Text(
                s.busy
                    ? '准备中…'
                    : canSend
                    ? '加密发送'
                    : '请选择已配对设备和连接方式',
              ),
            ),
          ],
        ),
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final s = widget.s;
    final d = selected == null ? null : s.peer(selected!);
    final right = Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        if (s.network['error'] != null)
          Padding(
            padding: const EdgeInsets.only(bottom: 14),
            child: Text(
              s.network['error'],
              style: TextStyle(color: Theme.of(context).colorScheme.error),
            ),
          ),
        if (d != null) ...[detail(d), const SizedBox(height: 16)],
        queue(d),
      ],
    );
    return LayoutBuilder(
      builder: (_, constraints) {
        if (constraints.maxWidth < 720) {
          return ListView(
            padding: const EdgeInsets.only(bottom: 24),
            children: [peers(), const SizedBox(height: 14), right],
          );
        }
        return Row(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Expanded(flex: 4, child: SingleChildScrollView(child: peers())),
            const SizedBox(width: 18),
            Expanded(
              flex: 6,
              child: SingleChildScrollView(
                padding: const EdgeInsets.only(bottom: 24),
                child: right,
              ),
            ),
          ],
        );
      },
    );
  }
}
