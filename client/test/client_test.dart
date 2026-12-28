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
      expect(s.progress.value['t']!['transferred'], 1);
      await tester.pump();
      expect(s.progress.value['t']!['transferred'], 79);
      expect(stages, 1);
      expect(counts, 1);
      s.event('file-transfer-progress', {...task, 'stage': 'paused'});
      expect(s.progress.value['t']!['stage'], 'paused');
      s.event('file-transfer-progress', {...task, 'stage': 'paused'});
      s.event('file-transfer-result', {
        ...task,
        'message': 'done',
        'status': 'completed',
        'atMs': 100,
      });
      await tester.pump();
      expect(s.progress.value, isEmpty);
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
      expect(s.progress.value, isEmpty);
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
}
