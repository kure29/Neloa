import 'dart:io';
import 'package:material_ui/material_ui.dart';
import 'package:url_launcher/url_launcher.dart';
import 'package:share_plus/share_plus.dart';
import 'session.dart';

class Empty extends StatelessWidget {
  const Empty(this.label, this.back, {super.key});
  final String label;
  final VoidCallback back;
  @override
  Widget build(BuildContext context) => Center(
    child: Column(
      mainAxisSize: MainAxisSize.min,
      children: [
        Icon(
          Icons.inbox_outlined,
          size: 54,
          color: Theme.of(context).colorScheme.primary,
        ),
        const SizedBox(height: 18),
        Text(label, style: Theme.of(context).textTheme.titleMedium),
        const SizedBox(height: 18),
        FilledButton.tonal(onPressed: back, child: const Text('前往设备页')),
      ],
    ),
  );
}

class Transfers extends StatelessWidget {
  const Transfers(this.s, this.back, {super.key});
  final Session s;
  final VoidCallback back;
  @override
  Widget build(BuildContext context) => ValueListenableBuilder(
    valueListenable: s.taskOrder,
    builder: (_, list, _) {
      if (list.isEmpty) return Empty('当前没有传输任务', back);
      return ListView.separated(
        key: const PageStorageKey('transfers'),
        itemCount: list.length,
        separatorBuilder: (_, _) => const SizedBox(height: 10),
        itemBuilder: (_, i) => ValueListenableBuilder(
          key: ObjectKey(list[i]),
          valueListenable: list[i],
          builder: (context, t, _) {
            final id = t['transferId'], stage = t['stage'];
            final done = t['transferred'] as int,
                total = t['size'] as int,
                rate = t['bytesPerSecond'] as int;
            final paused = stage == 'paused', active = stage == 'transferring';
            final value = total > 0 ? (done / total).clamp(0.0, 1.0) : 0.0;
            final seconds = rate <= 0 ? 0 : ((total - done) / rate).ceil();
            return Card(
              key: ValueKey(id),
              child: Padding(
                padding: const EdgeInsets.all(18),
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    Row(
                      children: [
                        Icon(
                          t['direction'] == 'sent'
                              ? Icons.north_east
                              : Icons.south_west,
                        ),
                        const SizedBox(width: 12),
                        Expanded(
                          child: Column(
                            crossAxisAlignment: CrossAxisAlignment.start,
                            children: [
                              Text(
                                t['name'],
                                maxLines: 2,
                                overflow: TextOverflow.ellipsis,
                                style: Theme.of(context).textTheme.titleMedium,
                              ),
                              Text(
                                t['peerName'],
                                maxLines: 1,
                                overflow: TextOverflow.ellipsis,
                              ),
                            ],
                          ),
                        ),
                        if (t['canPause'] == true)
                          IconButton(
                            tooltip: paused ? '继续' : '暂停',
                            onPressed: () => s.run(() async {
                              if (await s.call('pause', {
                                    'transferId': id,
                                    'paused': !paused,
                                  }) !=
                                  true) {
                                s.toast('传输已结束');
                              }
                            }),
                            icon: Icon(paused ? Icons.play_arrow : Icons.pause),
                          ),
                        IconButton(
                          tooltip: '取消传输',
                          onPressed: () => s.run(() async {
                            await s.call('cancel', {'transferId': id});
                          }),
                          icon: const Icon(Icons.close),
                        ),
                      ],
                    ),
                    const SizedBox(height: 14),
                    LinearProgressIndicator(
                      value: active || paused ? value : null,
                      minHeight: 6,
                      borderRadius: BorderRadius.circular(6),
                    ),
                    const SizedBox(height: 10),
                    Wrap(
                      spacing: 10,
                      children: [
                        Text(stages[stage] ?? stage),
                        Text('${bytes(done)} / ${bytes(total)}'),
                        if (active || paused) Text('${(100 * value).round()}%'),
                        if (active && rate > 0) Text('${bytes(rate)}/s'),
                        if (active && seconds > 0)
                          Text(
                            seconds < 60
                                ? '约剩 $seconds 秒'
                                : '约剩 ${(seconds / 60).ceil()} 分钟',
                          ),
                      ],
                    ),
                  ],
                ),
              ),
            );
          },
        ),
      );
    },
  );
}

Future<bool> confirm(BuildContext context, String title, String detail) async =>
    await showDialog<bool>(
      context: context,
      builder: (c) => AlertDialog(
        title: Text(title),
        content: Text(detail),
        actions: [
          TextButton(
            onPressed: () => Navigator.pop(c, false),
            child: const Text('取消'),
          ),
          FilledButton(
            onPressed: () => Navigator.pop(c, true),
            child: const Text('确认'),
          ),
        ],
      ),
    ) ??
    false;

class HistoryFilter {
  String query = '', direction = 'all';
}

class Records extends StatefulWidget {
  const Records(this.s, this.back, this.filter, {super.key});
  final HistoryFilter filter;
  final Session s;
  final VoidCallback back;
  @override
  State<Records> createState() => _RecordsState();
}

class _RecordsState extends State<Records> {
  @override
  Widget build(BuildContext context) {
    final s = widget.s, filter = widget.filter;
    final query = filter.query.trim().toLowerCase();
    return ValueListenableBuilder(
      valueListenable: s.history,
      builder: (context, records, _) {
        if (records.isEmpty) return Empty('还没有传输记录', widget.back);
        final list = records
            .where(
              (r) =>
                  (filter.direction == 'all' ||
                      filter.direction == r['direction']) &&
                  '${r['name']} ${r['peerName']} ${r['message']} ${stages[r['status']]}'
                      .toLowerCase()
                      .contains(query),
            )
            .toList();
        return Column(
          children: [
            TextFormField(
              initialValue: filter.query,
              decoration: const InputDecoration(
                prefixIcon: Icon(Icons.search),
                hintText: '搜索文件、设备或状态',
                isDense: true,
              ),
              onChanged: (v) => setState(() => filter.query = v),
            ),
            const SizedBox(height: 8),
            Row(
              children: [
                Expanded(
                  child: Wrap(
                    spacing: 6,
                    children: [
                      for (final entry in {
                        'all': '全部',
                        'sent': '发送',
                        'received': '接收',
                      }.entries)
                        ChoiceChip(
                          showCheckmark: false,
                          label: Text(entry.value),
                          selected: filter.direction == entry.key,
                          onSelected: (_) =>
                              setState(() => filter.direction = entry.key),
                        ),
                    ],
                  ),
                ),
                IconButton(
                  tooltip: '清空记录',
                  onPressed: () async {
                    if (await confirm(context, '清空全部记录？', '只清除本机记录，文件会保留。')) {
                      s.saveHistory([]);
                    }
                  },
                  icon: const Icon(Icons.delete_sweep_outlined),
                ),
              ],
            ),
            Expanded(
              child: list.isEmpty
                  ? const Center(child: Text('没有匹配的记录'))
                  : ListView.separated(
                      key: const PageStorageKey('records'),
                      itemCount: list.length,
                      separatorBuilder: (_, _) => const SizedBox(height: 8),
                      itemBuilder: (context, i) {
                        final r = list[i],
                            sent = r['direction'] == 'sent',
                            ok = r['status'] == 'completed';
                        final date = DateTime.fromMillisecondsSinceEpoch(
                          r['atMs'],
                        );
                        final path = r['path'] as String?;
                        return Card(
                          key: ValueKey(r['transferId']),
                          child: ListTile(
                            leading: Icon(
                              sent ? Icons.north_east : Icons.south_west,
                              color: ok
                                  ? Colors.teal
                                  : Theme.of(context).colorScheme.error,
                            ),
                            title: Text(
                              r['name'],
                              maxLines: 1,
                              overflow: TextOverflow.ellipsis,
                            ),
                            subtitle: Text(
                              "${r['peerName']} · ${stages[r['status']]}\n${date.toString().substring(0, 16)} · ${bytes(r['size'])}",
                            ),
                            onTap: () => showDialog<void>(
                              context: context,
                              builder: (c) => AlertDialog(
                                title: Text(r['name']),
                                content: SingleChildScrollView(
                                  child: SelectableText(
                                    [
                                      r['message'],
                                      path,
                                      r['sha256'],
                                    ].whereType<String>().join('\n\n'),
                                  ),
                                ),
                              ),
                            ),
                            trailing: PopupMenuButton<String>(
                              onSelected: (action) => s.run(() async {
                                if (action == 'remove') {
                                  s.saveHistory(
                                    s.history.value
                                        .where((item) => item != r)
                                        .toList(),
                                  );
                                }
                                if (action == 'retry') {
                                  await s.send(r['peerId'], retry: r);
                                }
                                if (action == 'share' && context.mounted) {
                                  final box =
                                      context.findRenderObject() as RenderBox;
                                  final anchor =
                                      box.localToGlobal(Offset.zero) & box.size;
                                  if (!await File(path!).exists()) {
                                    throw '文件已移动或删除';
                                  }
                                  await SharePlus.instance.share(
                                    ShareParams(
                                      files: [XFile(path)],
                                      sharePositionOrigin: anchor,
                                    ),
                                  );
                                }
                                if (action == 'open' &&
                                    !await launchUrl(File(path!).parent.uri)) {
                                  throw '无法打开文件夹';
                                }
                              }),
                              itemBuilder: (_) => [
                                if (sent && !ok && s.retryPath(r) != null)
                                  const PopupMenuItem(
                                    value: 'retry',
                                    child: Text('重试'),
                                  ),
                                if (!desktop && !sent && path != null && ok)
                                  const PopupMenuItem(
                                    value: 'share',
                                    child: Text('分享或保存文件'),
                                  ),
                                if (desktop && path != null && ok)
                                  const PopupMenuItem(
                                    value: 'open',
                                    child: Text('打开文件夹'),
                                  ),
                                const PopupMenuItem(
                                  value: 'remove',
                                  child: Text('删除记录'),
                                ),
                              ],
                            ),
                          ),
                        );
                      },
                    ),
            ),
          ],
        );
      },
    );
  }
}
