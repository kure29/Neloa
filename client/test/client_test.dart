import 'dart:async';
import 'package:desktop_drop/desktop_drop.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:neloa/session.dart';
import 'package:neloa/main.dart';
import 'package:neloa/decisions.dart';
import 'package:shared_preferences_platform_interface/in_memory_shared_preferences_async.dart';
import 'package:shared_preferences_platform_interface/shared_preferences_async_platform_interface.dart';

const peer = <String, dynamic>{
  'id': 'p',
  'name': 'Studio',
  'platform': 'windows',
  'protocolVersion': 1,
  'minProtocolVersion': 1,
  'addresses': ['127.0.0.1'],
  'fingerprint': '1234',
};
const pair = <String, dynamic>{
  'peer': peer,
  'sessionId': 'a',
  'direction': 'incoming',
  'code': '012345',
};
const task = <String, dynamic>{
  'name': 'demo.pdf',
  'size': 100,
  'peerName': 'Studio',
  'peerId': 'p',
  'transferId': 't',
  'stage': 'transferring',
  'transferred': 1,
  'bytesPerSecond': 10,
  'direction': 'sent',
  'canPause': true,
};
Session session(List<String> calls) {
  final s = Session(
    request: (op, args) async {
      calls.add(op);
      if (op == 'inspect') {
        return {...args, 'name': 'example.txt', 'folder': false, 'size': 123};
      }
      if (op == 'diagnostics') {
        return {
          'checks': [
            {'label': '本地网络', 'detail': '网络正常', 'guidance': null},
          ],
          'firewallGuidance': '请允许局域网访问',
        };
      }
      return true;
    },
  );
  s.apply({
    'local': {'name': 'Office'},
    'security': {
      'network': {'active': true},
      'trustedDevices': <Data>[],
    },
    'discovery': {
      'peers': [peer],
    },
    'relay': <String, dynamic>{},
    'directory': {'path': 'Downloads'},
    'clipboard': <String, dynamic>{},
  });
  return s;
}

void main() {
  setUp(() {
    SharedPreferencesAsyncPlatform.instance =
        InMemorySharedPreferencesAsync.empty();
  });
  test('Windows reuses the Tauri device and trust directory', () {
    expect(
      coreDirectory(r'C:\Users\user\AppData\Roaming\com.kure29\neloa'),
      r'C:\Users\user\AppData\Roaming\com.kure29.neloa',
    );
    expect(coreDirectory(r'D:\Custom'), r'D:\Custom');
  });
  test('QR binds the session, code and opposite role', () {
    expect(pairingQr(pair, opposite: true), 'neloa-pair-v1:outgoing:a:012345');
    expect(pairingQr(pair), isNot(pairingQr(pair, opposite: true)));
  });
  testWidgets(
    'progress is isolated and a terminal result wins over a pending frame',
    (tester) async {
      final s = session([]);
      var renders = 0, stages = 0, counts = 0;
      s.peerStages.addListener(() => stages++);
      s.activeCount.addListener(() => counts++);
      s.addListener(() => renders++);
      s.event('file-transfer-progress', task);
      for (int i = 2; i < 80; i++) {
        s.event('file-transfer-progress', {...task, 'transferred': i});
      }
      expect(s.progress['t']!.value['transferred'], 1);
      await tester.pump();
      expect(s.progress['t']!.value['transferred'], 79);
      expect(stages, 1);
      expect(counts, 1);
      s.event('file-transfer-progress', {...task, 'stage': 'paused'});
      expect(s.progress['t']!.value['stage'], 'paused');
      s.event('file-transfer-progress', {...task, 'stage': 'paused'});
      s.event('file-transfer-result', {
        ...task,
        'message': 'done',
        'status': 'completed',
        'atMs': 100,
      });
      await tester.pump();
      expect(s.progress, isEmpty);
      expect(s.history.value.single['status'], 'completed');
      expect(renders, 0);
      expect(stages, 3);
      expect(counts, 2);
      s.dispose();
    },
  );
  test('sending requires a paired device and explicit route', () async {
    final calls = <String>[];
    final s = session(calls);
    s.files.add({
      'path': '/example',
      'size': 10,
      'name': 'example',
      'folder': false,
    });
    await expectLater(s.send('p'), throwsA(isA<String>()));
    s.trusted = [peer];
    await expectLater(s.send('p'), throwsA(isA<String>()));
    expect(calls, isEmpty);
    s.trusted = [
      {...peer, 'transportPreference': 'lan'},
    ];
    await s.send('p');
    expect(calls, ['send']);
    expect(s.files, isEmpty);
  });
  for (final accept in [true, false]) {
    test(
      'batch choice $accept binds peer, folder and a single use of each index',
      () async {
        final replies = <Data>[];
        final s = Session(
          request: (op, args) async {
            expect(op, 'decide');
            replies.add(args);
          },
        );
        Data offer(String id, int index) => {
          ...task,
          'transferId': id,
          'destination': 'Downloads',
          'name': '$index.pdf',
          'batch': {
            'id': 'bound-by-rust',
            'index': index,
            'files': [
              for (int i = 0; i < 3; i++) {'name': '$i.pdf', 'size': 100},
            ],
          },
        };
        s.event('file-offer', offer('a', 0));
        s.event('file-offer', offer('b', 1));
        s.event('pairing-request', {...pair, 'sessionId': 'other'});
        expect(replies, isEmpty);
        await s.decide(s.decisions.value.first, accept);
        s.event('file-offer', {...offer('c', 2), 'peerId': 'other'});
        s.event('file-offer', {...offer('d', 2), 'destination': 'Documents'});
        s.event('file-offer', offer('e', 2));
        s.event('file-offer', offer('f', 2));
        expect(replies, [
          for (final id in ['a', 'b', 'e'])
            {'transferId': id, 'accepted': accept},
        ]);
        expect(
          s.decisions.value.map((d) => d['sessionId'] ?? d['transferId']),
          ['other', 'c', 'd', 'f'],
        );
        expect(s.decisions.value.last['batch'], isNull);
        s.dispose();
      },
    );
  }
  testWidgets(
    'disconnect during consent closes offer and preserves failure for retry',
    (tester) async {
      final s = session([]);
      s.event('file-offer', {...task, 'destination': 'Downloads'});
      s.event('file-transfer-progress', task);
      s.event('file-transfer-progress', {...task, 'transferred': 2});
      s.event('file-transfer-result', {
        ...task,
        'atMs': 0,
        'status': 'failed',
        'message': '连接断开',
        'path': 'demo.pdf',
      });
      await tester.pump();
      expect(s.decisions.value, isEmpty);
      expect(s.progress, isEmpty);
      expect(s.history.value.single['status'], 'failed');
      expect(s.history.value.single['path'], 'demo.pdf');
      s.dispose();
    },
  );
  for (final width in [320.0, 360.0, 1100.0]) {
    testWidgets('devices, decisions and live progress at $width', (
      tester,
    ) async {
      tester.view.devicePixelRatio = 1;
      tester.view.physicalSize = Size(width, 800);
      addTearDown(tester.view.reset);
      final calls = <String>[], s = session(calls);
      await tester.pumpWidget(Neloa(s));
      await tester.pumpAndSettle();
      expect(find.text('Studio'), findsOneWidget);
      await tester.tap(find.text('Studio'));
      await tester.pumpAndSettle();
      expect(find.text('开始配对'), findsOneWidget);
      expect(calls, isEmpty);
      s.enqueue(pair);
      s.enqueue({...task, 'destination': 'Downloads'});
      await tester.pumpAndSettle();
      expect(find.text('012  345'), findsOneWidget);
      await tester.tap(find.text('拒绝'));
      await tester.pumpAndSettle();
      expect(find.text('接收文件'), findsOneWidget);
      expect(calls, ['confirm']);
      await tester.tap(find.text('接收文件'));
      await tester.pumpAndSettle();
      expect(calls, ['confirm', 'decide']);
      s.event('file-transfer-progress', task);
      await tester.pumpAndSettle();
      await tester.tap(find.byIcon(Icons.swap_vert_rounded).first);
      await tester.pumpAndSettle();
      expect(find.text('demo.pdf'), findsOneWidget);
      await tester.tap(find.byTooltip('暂停'));
      await tester.pumpAndSettle();
      expect(calls.last, 'pause');
      await tester.tap(find.byIcon(Icons.tune_rounded).first);
      await tester.pumpAndSettle();
      expect(find.text('剪贴板同步'), findsOneWidget);
      await tester.ensureVisible(find.text('连接诊断'));
      await tester.pumpAndSettle();
      await tester.tap(find.text('连接诊断'));
      await tester.pumpAndSettle();
      expect(find.text('网络正常'), findsOneWidget);
      expect(tester.takeException(), isNull);
    });
  }
  testWidgets('only dirty transfers rebuild, and queued items come last', (
    tester,
  ) async {
    final s = session([]);
    addTearDown(s.dispose);
    void update(String id, String stage, [int n = 1]) => s.event(
      'file-transfer-progress',
      {...task, 'transferId': id, 'stage': stage, 'transferred': n},
    );
    update('a', 'queued');
    update('b', 'transferring');
    expect(s.taskOrder.value, [s.progress['b'], s.progress['a']]);
    var order = 0, idle = 0, running = 0;
    s.taskOrder.addListener(() => order++);
    s.progress['a']!.addListener(() => idle++);
    s.progress['b']!.addListener(() => running++);
    for (var n = 2; n <= 100; n++) {
      update('b', 'transferring', n);
    }
    await tester.pump();
    expect([order, idle, running], [0, 0, 1]);
    update('a', 'transferring');
    expect([order, idle, running], [1, 1, 1]);
    expect(s.taskOrder.value, [s.progress['a'], s.progress['b']]);
  });

  test(
    'file inspection is bounded, incremental and ordered despite failed items',
    () async {
      final pending = <String, Completer<Data>>{};
      final s = Session(
        request: (op, args) async {
          expect(op, 'inspect');
          final c = Completer<Data>();
          pending[args['path']] = c;
          return c.future;
        },
      );
      addTearDown(s.dispose);
      final loading = s.addPaths(['a', 'b', 'b', 'c', 'd']);
      expect(pending.keys, ['a', 'b', 'c']);
      expect(s.busy, isTrue);
      await expectLater(s.addPaths(['e']), throwsA(isA<String>()));
      pending['b']!.complete({'path': 'b'});
      await Future<void>.delayed(Duration.zero);
      expect(s.files.single['path'], 'b');
      expect(s.inspecting.value, (1, 4));
      pending['d']!.complete({'path': 'd'});
      pending['c']!.completeError('missing');
      pending['a']!.complete({'path': 'a'});
      await loading;
      expect(s.files.map((f) => f['path']), ['a', 'b', 'd']);
      expect(s.inspecting.value, isNull);
      expect(s.busy, isFalse);
    },
  );

  test(
    'file limit includes previously staged items and ignores duplicates',
    () async {
      final s = Session(request: (_, args) async => args);
      addTearDown(s.dispose);
      await s.addPaths(['0']);
      await s.addPaths(List.generate(30, (i) => '$i'));
      expect(s.files.length, 20);
      expect(s.files.last['path'], '19');
    },
  );

  testWidgets(
    'mobile selection, history search and direction survive navigation',
    (tester) async {
      tester.view.devicePixelRatio = 1;
      tester.view.physicalSize = const Size(360, 800);
      addTearDown(tester.view.reset);
      final s = session([]);
      s.history.value = [
        {...task, 'status': 'completed', 'atMs': 0},
      ];
      await tester.pumpWidget(Neloa(s));
      await tester.pumpAndSettle();
      Future<void> tap(Finder item) async {
        await tester.tap(item.first);
        await tester.pumpAndSettle();
      }

      await tap(find.text('Studio'));
      await tap(find.byIcon(Icons.history_rounded));
      await tester.enterText(find.byType(TextField), 'DeMo');
      await tap(find.text('发送'));
      await tap(find.byIcon(Icons.devices_rounded));
      expect(find.text('开始配对'), findsOneWidget);
      await tap(find.text('返回设备列表'));
      expect(find.text('开始配对'), findsNothing);
      await tap(find.byIcon(Icons.history_rounded));
      expect(find.text('DeMo'), findsOneWidget);
      expect(find.text('demo.pdf'), findsOneWidget);
      expect(
        tester
            .widget<ChoiceChip>(find.widgetWithText(ChoiceChip, '发送'))
            .selected,
        isTrue,
      );
    },
  );

  testWidgets('large peer list builds lazily and restores scroll position', (
    tester,
  ) async {
    final s = session([]);
    s.discovery = {
      'peers': List.generate(
        500,
        (i) => {...peer, 'id': 'p$i', 'name': 'Peer $i'},
      ),
    };
    await tester.pumpWidget(Neloa(s));
    await tester.pumpAndSettle();
    expect(find.byType(ListTile).evaluate().length, lessThan(40));
    await tester.drag(
      find.byType(CustomScrollView).first,
      const Offset(0, -1400),
    );
    await tester.pumpAndSettle();
    expect(find.text('Peer 0'), findsNothing);
    await tester.tap(find.byIcon(Icons.swap_vert_rounded).first);
    await tester.pumpAndSettle();
    await tester.tap(find.byIcon(Icons.devices_rounded).first);
    await tester.pumpAndSettle();
    expect(find.text('Peer 0'), findsNothing);
    expect(find.byType(ListTile), findsWidgets);
  });

  testWidgets(
    'desktop drop selects a peer and never sends or silently retargets',
    (tester) async {
      tester.view.devicePixelRatio = 1;
      tester.view.physicalSize = const Size(1100, 800);
      addTearDown(tester.view.reset);
      final calls = <String>[], s = session(calls);
      s.trusted = [
        {...peer, 'transportPreference': 'lan'},
      ];
      s.discovery = {
        'peers': [
          peer,
          {...peer, 'id': 'other', 'name': 'Other'},
        ],
      };
      await tester.pumpWidget(Neloa(s));
      await tester.pumpAndSettle();
      Future<void> drop(String name) async {
        final position = tester.getCenter(find.text(name).first);
        final target = tester.widget<DropTarget>(find.byType(DropTarget));
        target.onDragEntered!(
          DropEventDetails(localPosition: position, globalPosition: position),
        );
        await tester.pump();
        expect(find.textContaining('松开以选择 $name'), findsOneWidget);
        target.onDragDone!(
          DropDoneDetails(
            files: [DropItemFile('/$name')],
            localPosition: position,
            globalPosition: position,
          ),
        );
        await tester.pumpAndSettle();
      }

      await drop('Studio');
      expect(find.text('加密发送'), findsOneWidget);
      expect(s.files.single['path'], '/Studio');
      await drop('Other');
      await tester.tap(find.text('取消'));
      await tester.pumpAndSettle();
      expect(s.files.single['path'], '/Studio');
      expect(find.text('加密发送'), findsOneWidget);
      expect(calls, ['inspect']);
    },
  );

  testWidgets(
    'Android passes URIs unchanged and shares one service across active tasks',
    (tester) async {
      const channel = MethodChannel('test/transfer');
      final states = <bool>[];
      tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(channel, (
        call,
      ) async {
        if (call.method == 'pick') return ['content://docs/1%2F2'];
        expect(call.method, 'active');
        states.add(call.arguments as bool);
        return null;
      });
      final s = Session(
        transferChannel: channel,
        request: (_, args) async => args,
      );
      await s.pickDocuments();
      expect(s.files.single['path'], 'content://docs/1%2F2');
      expect(states, isEmpty);
      s.event('file-transfer-progress', task);
      s.event('file-transfer-progress', {...task, 'transferId': 'u'});
      s.event('file-transfer-result', {...task, 'message': 'done'});
      await tester.pump();
      expect(states, [true]);
      s.event('file-transfer-progress', {
        ...task,
        'transferId': 'u',
        'stage': 'paused',
      });
      s.event('file-transfer-progress', {...task, 'transferId': 'u'});
      s.event('file-transfer-result', {
        ...task,
        'transferId': 'u',
        'message': 'done',
      });
      await tester.pump();
      expect(states, [true, false, true, false]);
      s.dispose();
    },
  );
  test('document retry uses a session grant without storing the URI', () async {
    const uri = 'content://docs/42';
    final paths = <String>[];
    final file = {
      'path': uri,
      'name': 'demo.pdf',
      'size': 100,
      'folder': false,
    };
    final s = Session(
      request: (op, args) async {
        paths.add(args['path']);
        if (op == 'inspect') return file;
        return 't';
      },
    );
    addTearDown(s.dispose);
    s.discovery = {
      'peers': [peer],
    };
    s.trusted = [
      {...peer, 'transportPreference': 'lan'},
    ];
    s.files.add(file);
    await s.send('p');
    s.event('file-transfer-result', {
      ...task,
      'status': 'failed',
      'message': 'failed',
      'path': null,
    });
    final failed = s.history.value.single;
    expect(s.retryPath(failed), uri);
    await Future<void>.delayed(Duration.zero);
    expect(await s.prefs.getString('history'), isNot(contains(uri)));
    await s.send('p', retry: failed);
    expect(paths, [uri, uri, uri]);
    s.saveHistory([]);
    expect(s.retryPath(failed), isNull);
    await Future<void>.delayed(Duration.zero);
    expect(await s.prefs.getString('history'), '[]');
  });
}
