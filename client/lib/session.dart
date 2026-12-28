import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:math';

import 'package:material_ui/material_ui.dart';
import 'package:flutter/services.dart';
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
  Session({Request? request}) : _request = request ?? _native;
  final Request _request;
  Future<dynamic> call(String op, [Data args = const {}]) => _request(op, args);
  final messages = StreamController<String>.broadcast();
  final progress = ValueNotifier<Map<String, Data>>({});
  final activeCount = ValueNotifier(0);
  final peerStages = ValueNotifier<Map<String, String>>({});
  final decisions = ValueNotifier<List<Data>>([]);
  final history = ValueNotifier<List<Data>>([]);
  final theme = ValueNotifier(ThemeMode.system);
  final files = <Data>[];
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
        _pending[id] = data;
        if (progress.value[id]?['stage'] != data['stage']) {
          _publish();
          _updateActivity();
        } else {
          _frame ??= WidgetsBinding.instance.scheduleFrameCallback((_) {
            _frame = null;
            _publish();
          });
        }
        return;
      case 'file-transfer-result':
        final id = data['transferId'] as String;
        _pending.remove(id);
        progress.value = {...progress.value}..remove(id);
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
    activeCount.value = progress.value.length;
    final activity = <String, String>{};
    for (final t in progress.value.values) {
      final id = t['peerId'] as String;
      if (activity[id] == null || activity[id] == 'queued') {
        activity[id] = t['stage'];
      }
    }
    peerStages.value = activity;
  }

  void _publish() {
    if (_pending.isEmpty) return;
    progress.value = {...progress.value, ..._pending};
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
    history.value = rows;
    _saving = _saving
        .then((_) => prefs.setString('history', jsonEncode(rows)))
        .catchError((Object e) {
          toast('记录保存失败：$e');
        });
  }

  Future<void> addPaths(Iterable<String> paths) async {
    for (final path in paths) {
      if (files.length >= 20) {
        toast('每次最多选择 20 项');
        break;
      }
      if (files.any((f) => f['path'] == path)) continue;
      final file = await call('inspect', {'path': path});
      if (!_closed &&
          files.length < 20 &&
          !files.any((f) => f['path'] == path)) {
        files.add(file);
      }
    }
    if (!_closed) notifyListeners();
  }

  Future<void> send(String peerId, {Data? retry}) async {
    if (busy) return;
    if (peer(peerId) == null || trust(peerId) == null) throw '请先连接已配对的设备';
    if (!routes.containsKey(trust(peerId)?['transportPreference'])) {
      throw '请先选择连接方式';
    }
    busy = true;
    notifyListeners();
    try {
      final items = retry == null
          ? [...files]
          : [
              await call('inspect', {'path': retry['path']}) as Data,
            ];
      final random = Random.secure();
      final batchId = List.generate(
        16,
        (_) => random.nextInt(256).toRadixString(16).padLeft(2, '0'),
      ).join();
      final batch =
          items.length > 1 && items.every((f) => f['folder'] == false);
      for (final (index, f) in items.indexed) {
        try {
          await call('send', {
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
          if (retry == null) files.remove(f);
        } catch (e) {
          toast(e);
        }
      }
    } finally {
      busy = false;
      if (!_closed) notifyListeners();
    }
  }

  @override
  void dispose() {
    _closed = true;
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
    progress.dispose();
    activeCount.dispose();
    peerStages.dispose();
    history.dispose();
    theme.dispose();
    decisions.dispose();
    super.dispose();
  }
}
