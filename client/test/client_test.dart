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
    'relay': <String,dynamic>{},
    'directory': {'path': 'Downloads'},
    'clipboard': <String,dynamic>{},
  });
  return s;
}

void main() {
  setUp(() {
    SharedPreferencesAsyncPlatform.instance =
        InMemorySharedPreferencesAsync.empty();
  });
  test('QR binds the session, code and opposite role', () {
    expect(pairingQr(pair, opposite: true), 'neloa-pair-v1:outgoing:a:012345');
    expect(pairingQr(pair), isNot(pairingQr(pair, opposite: true)));
  });
  testWidgets(
    'progress is isolated and a terminal result wins over a pending frame',
    (tester) async {
      final s = session([]);
      var renders = 0;
      s.addListener(() => renders++);
      s.event('file-transfer-progress', task);
      for (int i = 2; i < 80; i++) {
        s.event('file-transfer-progress', {...task, 'transferred': i});
      }
      expect(s.progress.value['t']!['transferred'], 1);
      await tester.pump();
      expect(s.progress.value['t']!['transferred'], 79);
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
  for (final width in [360.0, 1100.0]) {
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
      expect(tester.takeException(), isNull);
    });
  }
}
