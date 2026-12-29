import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:math';

import 'package:material_ui/material_ui.dart';
import 'package:flutter/services.dart';
import 'package:flutter/foundation.dart' show listEquals, mapEquals;
import 'package:flutter_rust_bridge/flutter_rust_bridge_for_generated.dart'
    show ExternalLibrary;
import 'package:path_provider/path_provider.dart';
import 'package:shared_preferences/shared_preferences.dart';

import 'bridge/frb_generated.dart';
import 'bridge/api.dart' as rust;

typedef Data = Map<String, dynamic>;
typedef Request = Future<dynamic> Function(String, Data);
bool get desktop => !Platform.isIOS && !Platform.isAndroid;
const routes = {
  'lan': '局域网',
  'peerToPeer': '点对点 Wi-Fi',
  'bluetooth': '蓝牙',
  'relay': '中继',
};
const stages = {
  'queued': '等待发送',
  'connecting': '连接中',
  'waiting': '等待确认',
  'hashing': '计算校验值',
  'resuming': '核对续传数据',
  'paused': '已暂停',
  'transferring': '传输中',
  'verifying': '校验并写入',
  'completed': '已完成',
  'rejected': '已拒绝',
  'failed': '失败',
  'cancelled': '已取消',
};
String bytes(num n) {
  var size = n.toDouble();
  for (final u in ['B', 'KB', 'MB', 'GB', 'TB']) {
    if (size < 1024 || u == 'TB') {
      return '${size.toStringAsFixed(u == 'B' ? 0 : 1)} $u';
    }
    size /= 1024;
  }
  return '0 B';
}

// Load only the library bundled with this executable, regardless of the
// directory from which the user launches the app.
ExternalLibrary? _bundledLibrary() {
  final base = File(Platform.resolvedExecutable).parent;
  if (Platform.isLinux) {
    return ExternalLibrary.open('${base.path}/lib/libneloa_lib.so');
  }
  if (Platform.isWindows) {
    return ExternalLibrary.open('${base.path}\\neloa_lib.dll');
  }
  if (Platform.isIOS || Platform.isMacOS) {
    return ExternalLibrary.process(iKnowHowToUseIt: true);
  }
  return null; // Android loads the ABI-specific library from the APK.
}

// Windows path_provider uses the runner's CompanyName and ProductName.
// Keep the same RoamingAppData subdirectory as the installed Tauri app.
String coreDirectory(String support) {
  const suffix = r'\com.kure29\neloa';
  if (support.toLowerCase().endsWith(suffix)) {
    return '${support.substring(0, support.length - suffix.length)}\\com.kure29.neloa';
  }
  return support;
}

Future<dynamic> _native(String op, Data args) async =>
    jsonDecode(await rust.command(request: jsonEncode({...args, 'op': op})));

// Rust binds the batch id to the authenticated device and exact manifest.
typedef _BatchKey = (String, String, String);
_BatchKey? _batchKey(Data item) => item['batch'] == null
    ? null
    : (
        item['peerId'] as String,
        item['destination'] as String,
        item['batch']['id'] as String,
      );

class _Consent {
  _Consent(this.accepted, Data batch)
    : remaining = {
        for (var i = 0; i < batch['files'].length; i++)
          if (i != batch['index']) i,
      };
  final bool accepted;
  final Set<int> remaining;
  final age = Stopwatch()..start();
}

class Session extends ChangeNotifier {
  Session({Request? request, MethodChannel? transferChannel})
    : _request = request ?? _native,
      _android =
          transferChannel ??
          (Platform.isAndroid
              ? const MethodChannel('com.kure29.neloa/transfer')
              : null);

  final MethodChannel? _android;
  bool _serviceActive = false;

  Future<void> pickDocuments() async {
    final paths = await _android!.invokeListMethod<String>('pick');
    if (!_closed && paths != null) await addPaths(paths);
  }

  // Keep a single service through preparation and concurrent transfers.
  // Failures (e.g. a background start restriction) must not abort the send.
  void _syncService() {
    final channel = _android;
    if (channel == null) return;
    final active =
        !_closed &&
        ((busy && inspecting.value == null) ||
            progress.values.any((row) => row.value['stage'] != 'paused'));
    if (active == _serviceActive) return;
    _serviceActive = active;
    unawaited(
      run(() async {
        try {
          await channel.invokeMethod<void>('active', active);
        } on PlatformException catch (e) {
          toast(e.message ?? '后台传输受限，请保持应用在前台');
        }
      }),
    );
  }

  final Request _request;
  Future<dynamic> call(String op, [Data args = const {}]) => _request(op, args);
  final messages = StreamController<String>.broadcast();
  final progress = <String, ValueNotifier<Data>>{};
  final taskOrder = ValueNotifier<List<ValueNotifier<Data>>>([]);
  final inspecting = ValueNotifier<(int, int)?>(null);
  final activeCount = ValueNotifier(0);
  final peerStages = ValueNotifier<Map<String, String>>({});
  final decisions = ValueNotifier<List<Data>>([]);
  final history = ValueNotifier<List<Data>>([]);
  final theme = ValueNotifier(ThemeMode.system);
  final files = <Data>[];
  // Android document grants are temporary. Keep the URI out of persisted
  // history but allow a failed transfer to be retried during this session.
  final _documentSources = <String, String>{};
  String? retryPath(Data item) =>
      item['path'] ?? _documentSources[item['transferId']];
  final prefs = SharedPreferencesAsync();
  StreamSubscription<String>? _events;
  Data local = {},
      network = {},
      discovery = {},
      relay = {},
      directory = {},
      clipboard = {};
  List<Data> trusted = [];
  List<Data> get peers => (discovery['peers'] as List? ?? []).cast<Data>();
  Data? trust(String id) => trusted.where((d) => d['id'] == id).firstOrNull;
  Data? peer(String id) => peers.where((d) => d['id'] == id).firstOrNull;
  String name(Data d) => trust(d['id'])?['alias'] ?? d['name'];
  bool busy = false;
  String? failure;
  bool ready = false;
  bool _closed = false;
  final _consents = <_BatchKey, _Consent>{};
  final _pending = <String, Data>{};
  int? _frame;
  Future<void> _saving = Future.value();
  void toast(Object text) {
    if (!_closed) messages.add(text.toString());
  }

  Future<void> start() async {
    try {
      await RustLib.init(externalLibrary: _bundledLibrary());
      final dir = await getApplicationSupportDirectory();
      final docs = desktop ? await getDownloadsDirectory() : null;
      final saved = await prefs.getString('history');
      if (saved != null) {
        try {
          history.value = (jsonDecode(saved) as List)
              .whereType<Data>()
              .take(200)
              .toList();
        } catch (_) {
          toast('本机记录无法读取');
        }
      }
      final mode = await prefs.getString('theme');
      theme.value =
          ThemeMode.values.where((v) => v.name == mode).firstOrNull ??
          ThemeMode.system;
      final connected = Completer<void>();
      _events = rust.listen().listen(
        (raw) {
          final e = jsonDecode(raw) as Data;
          if (e['event'] == 'ready') {
            if (!connected.isCompleted) connected.complete();
            return;
          }
          event(e['event'], e['data']);
        },
        onError: (Object e) {
          if (!connected.isCompleted) {
            connected.completeError(e);
          } else {
            toast(e);
          }
        },
      );
      await connected.future.timeout(const Duration(seconds: 10));
      apply(
        await call('init', {
          'data': Platform.isWindows ? coreDirectory(dir.path) : dir.path,
          if (Platform.isAndroid) 'cache': (await getTemporaryDirectory()).path,
          'downloads': (docs ?? await getApplicationDocumentsDirectory()).path,
        }),
      );
      // Network workers bind the listener asynchronously.
      await Future<void>.delayed(const Duration(milliseconds: 550));
      if (!_closed) await refresh();
    } catch (e) {
      if (!_closed) {
        failure = e.toString();
        notifyListeners();
      }
    }
  }

  void apply(Data data) {
    if (_closed) return;
    local = data['local'];
    discovery = data['discovery'];
    network = data['security']['network'];
    trusted = (data['security']['trustedDevices'] as List).cast<Data>();
    directory = data['directory'];
    clipboard = data['clipboard'];
    relay = data['relay'];
    ready = true;
    notifyListeners();
  }

  Future<void> refresh() async => apply(await call('snapshot'));
  Future<void> run(Future<void> Function() work) async {
    try {
      await work();
    } catch (e) {
      toast(e);
    }
  }

  Future<void> change(String op, Data args) async {
    await call(op, args);
    await refresh();
  }

  void event(String type, dynamic data) {
    if (_closed) return;
    switch (type) {
      case 'file-transfer-progress':
        final id = data['transferId'] as String;
        final row = progress[id];
        if (row == null || row.value['stage'] != data['stage']) {
          _pending.remove(id);
          (progress[id] ??= ValueNotifier<Data>(data)).value = data;
          _updateActivity();
        } else {
          _pending[id] = data;
          _frame ??= WidgetsBinding.instance.scheduleFrameCallback((_) {
            _frame = null;
            _publish();
          });
        }
        return;
      case 'file-transfer-result':
        final id = data['transferId'] as String;
        _pending.remove(id);
        progress.remove(id)?.dispose();
        if (data['status'] == 'completed') _documentSources.remove(id);
        _updateActivity();
        dismiss(id);
        saveHistory(
          [
            data,
            ...history.value.where((e) => e['transferId'] != id),
          ].take(200).cast<Data>().toList(),
        );
        toast(data['message']);
        return;
      case 'pairing-request':
      case 'file-offer':
        enqueue(data);
        return;
      case 'pairing-result':
        dismiss(data['sessionId']);
        toast(data['message']);
        return;
      case 'peers-changed':
        discovery = data;
      case 'local-device-changed':
        local = data;
      case 'trusted-devices-changed':
        trusted = (data as List).cast<Data>();
      case 'relay-status-changed':
        relay = data;
        unawaited(run(refresh));
      case 'clipboard-settings-changed':
        clipboard = data;
      case 'clipboard':
        unawaited(run(() => _clipboard(data)));
        return;
      case 'clipboard-sync-event':
        if (data['status'] != 'waiting') toast(data['message']);
        return;
      case 'network-error':
        toast(data);
        return;
      case 'test-message-received':
        toast('收到来自 ${data['peerName']} 的加密文本');
        return;
      default:
        return;
    }
    notifyListeners();
  }

  // Byte counters update the transfers page only. The device list and
  // navigation badge need updates only when tasks start, change stage or end.
  void _updateActivity() {
    _syncService();
    activeCount.value = progress.length;
    final running = <ValueNotifier<Data>>[], queued = <ValueNotifier<Data>>[];
    final activity = <String, String>{};
    for (final row in progress.values) {
      final t = row.value;
      (t['stage'] == 'queued' ? queued : running).add(row);
      final id = t['peerId'] as String;
      if (activity[id] == null || activity[id] == 'queued') {
        activity[id] = t['stage'];
      }
    }
    running.addAll(queued);
    if (!listEquals(taskOrder.value, running)) taskOrder.value = running;
    if (!mapEquals(peerStages.value, activity)) peerStages.value = activity;
  }

  void _publish() {
    if (_pending.isEmpty) return;
    for (final entry in _pending.entries) {
      progress[entry.key]?.value = entry.value;
    }
    _pending.clear();
  }

  Future<void> _clipboard(Data data) async {
    String? result;
    try {
      if (WidgetsBinding.instance.lifecycleState == AppLifecycleState.resumed &&
          clipboard['enabled'] == true) {
        if (data['text'] == null) {
          result = (await Clipboard.getData('text/plain'))?.text ?? '';
        } else {
          await Clipboard.setData(ClipboardData(text: data['text']));
          result = '';
        }
      }
    } finally {
      await call('clipboardReply', {'id': data['id'], 'text': result});
    }
  }

  bool _applyConsent(Data item) {
    final key = _batchKey(item);
    final consent = _consents[key];
    if (consent == null || consent.age.elapsed >= const Duration(minutes: 30)) {
      return false;
    }
    if (!consent.remaining.remove(item['batch']['index'])) return false;
    unawaited(
      run(() async {
        await call('decide', {
          'transferId': item['transferId'],
          'accepted': consent.accepted,
        });
      }),
    );
    return true;
  }

  void enqueue(Data data) {
    final id = data['sessionId'] ?? data['transferId'];
    if (!decisions.value.any(
      (d) => (d['sessionId'] ?? d['transferId']) == id,
    )) {
      if (_applyConsent(data)) return;
      // A repeated index needs fresh consent for this file alone.
      if (_consents.containsKey(_batchKey(data))) {
        data = {...data, 'batch': null};
      }
      decisions.value = [...decisions.value, data];
    }
  }

  void dismiss(String id) {
    if (decisions.value.isEmpty) return;
    decisions.value = decisions.value
        .where((d) => (d['sessionId'] ?? d['transferId']) != id)
        .toList();
  }

  Future<void> decide(Data item, bool accepted) async {
    final pair = item['sessionId'] != null;
    final key = pair ? 'sessionId' : 'transferId';
    await call(pair ? 'confirm' : 'decide', {
      key: item[key],
      'accepted': accepted,
    });
    if (_closed) return;
    dismiss(item[key]);
    final batchKey = _batchKey(item);
    if (batchKey == null) return;
    if (_consents.length >= 64) _consents.remove(_consents.keys.first);
    _consents[batchKey] = _Consent(accepted, item['batch']);
    for (final pending in decisions.value) {
      if (_batchKey(pending) != batchKey) continue;
      dismiss(pending['transferId']);
      enqueue(pending);
    }
  }

  void saveHistory(List<Data> rows) {
    if (_documentSources.isNotEmpty) {
      // A send can return its id before the first progress event arrives.
      // Only forget entries that have actually left the history.
      final retained = rows.map((row) => row['transferId']).toSet();
      for (final row in history.value) {
        final id = row['transferId'];
        if (!retained.contains(id)) _documentSources.remove(id);
      }
    }
    history.value = rows;
    _saving = _saving
        .then((_) async {
          // A newer snapshot can supersede a write that has not started yet.
          if (identical(history.value, rows)) {
            await prefs.setString('history', jsonEncode(rows));
          }
        })
        .catchError((Object e) {
          toast('记录保存失败：$e');
        });
  }

  Future<void> addPaths(Iterable<String> paths) async {
    if (busy) throw '正在准备文件，请稍后再试';
    final seen = files.map((f) => f['path'] as String).toSet();
    final remaining = 20 - files.length;
    final batch = paths.where(seen.add).take(remaining + 1).toList();
    if (batch.length > remaining) {
      batch.removeLast();
      toast('每次最多选择 20 项');
    }
    if (batch.isEmpty) return;
    busy = true;
    inspecting.value = (0, batch.length);
    notifyListeners();
    final start = files.length;
    final results = List<Data?>.filled(batch.length, null);
    int next = 0, done = 0, failed = 0;
    Object? firstError;
    Future<void> worker() async {
      while (!_closed && next < batch.length) {
        final index = next++;
        try {
          results[index] =
              await call('inspect', {'path': batch[index]}) as Data;
        } catch (e) {
          failed++;
          firstError ??= e;
        }
        if (_closed) return;
        // Show completed items immediately, preserving manifest order even
        // when a slow folder finishes after subsequent files.
        files.replaceRange(start, files.length, results.whereType<Data>());
        inspecting.value = (++done, batch.length);
      }
    }

    try {
      await Future.wait(List.generate(min(3, batch.length), (_) => worker()));
      if (failed > 0) toast('有 $failed 项无法添加：$firstError');
    } finally {
      busy = false;
      if (!_closed) {
        inspecting.value = null;
        notifyListeners();
      }
    }
  }

  Future<void> send(String peerId, {Data? retry}) async {
    if (busy) return;
    if (peer(peerId) == null || trust(peerId) == null) throw '请先连接已配对的设备';
    if (!routes.containsKey(trust(peerId)?['transportPreference'])) {
      throw '请先选择连接方式';
    }
    busy = true;
    _syncService();
    notifyListeners();
    try {
      final items = retry == null
          ? [...files]
          : [
              await call('inspect', {
                    'path': retryPath(retry) ?? (throw '请重新选择文件'),
                  })
                  as Data,
            ];
      final random = Random.secure();
      final batchId = List.generate(
        16,
        (_) => random.nextInt(256).toRadixString(16).padLeft(2, '0'),
      ).join();
      final batch =
          items.length > 1 &&
          items.every(
            (f) =>
                f['folder'] == false &&
                !(f['size'] == 0 &&
                    (f['path'] as String).startsWith('content://')),
          );
      for (final (index, f) in items.indexed) {
        try {
          final id = await call('send', {
            'peerId': peerId,
            'path': f['path'],
            'folder': f['folder'],
            if (batch)
              'batch': {
                'id': batchId,
                'index': index,
                'files': [
                  for (final file in items)
                    {'name': file['name'], 'size': file['size']},
                ],
              },
          });
          if (id is String && (f['path'] as String).startsWith('content://')) {
            final finished = history.value
                .where((r) => r['transferId'] == id)
                .firstOrNull;
            if (finished?['status'] != 'completed') {
              _documentSources[id] = f['path'];
            }
          }
          if (retry == null) files.remove(f);
        } catch (e) {
          toast(e);
        }
      }
    } finally {
      busy = false;
      _syncService();
      if (!_closed) notifyListeners();
    }
  }

  @override
  void dispose() {
    _closed = true;
    _syncService();
    if (_frame != null) {
      WidgetsBinding.instance.cancelFrameCallbackWithId(_frame!);
    }
    final subscription = _events;
    if (subscription != null) {
      unawaited(
        run(() async {
          try {
            await call('detach');
          } finally {
            await subscription.cancel();
          }
        }),
      );
    }
    messages.close();
    for (final row in progress.values) {
      row.dispose();
    }
    taskOrder.dispose();
    inspecting.dispose();
    activeCount.dispose();
    peerStages.dispose();
    history.dispose();
    theme.dispose();
    decisions.dispose();
    super.dispose();
  }
}
