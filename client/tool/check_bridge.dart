// Run against the built library. The optional offline startup check must run
// with Secret Service isolated to avoid reading or creating user credentials.
import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'package:flutter_rust_bridge/flutter_rust_bridge_for_generated.dart'
    show ExternalLibrary;
import 'package:neloa/bridge/frb_generated.dart';
import 'package:neloa/bridge/api.dart' as api;

Future<dynamic> call(String op, [Map<String, dynamic> args = const {}]) async =>
    jsonDecode(await api.command(request: jsonEncode({'op': op, ...args})));

Future<void> offlineStartup() async {
  if (!Platform.isLinux ||
      Platform.environment['DBUS_SESSION_BUS_ADDRESS'] !=
          'unix:path=/nonexistent') {
    throw StateError('Run with an isolated Linux Secret Service');
  }
  final tmp = await Directory.systemTemp.createTemp('neloa-session-');
  try {
    final state = await call('init', {
      'data': '${tmp.path}/data',
      'downloads': tmp.path,
    });
    if (state['security']['network']['active'] != false ||
        state['directory']['path'] != '${tmp.path}/Neloa') {
      throw StateError('Unexpected offline startup state');
    }
    final f = await File('${tmp.path}/demo.txt').writeAsString('Hello');
    final inspected = await call('inspect', {'path': f.path});
    if (inspected['size'] != 5 || inspected['folder'] != false) {
      throw StateError('File metadata mismatch');
    }
    await call('directory', {'path': tmp.path});
    final snapshot = await call('snapshot');
    if (snapshot['directory']['path'] != tmp.path ||
        snapshot['local']['id'] != state['local']['id']) {
      throw StateError('Unexpected device or directory after change');
    }
    if ((await call('diagnostics'))['checks'].isEmpty) {
      throw StateError('Missing diagnostics');
    }
  } finally {
    await tmp.delete(recursive: true);
  }
}

Future<void> main(List<String> args) async {
  await RustLib.init(
    externalLibrary: ExternalLibrary.open(File(args.first).absolute.path),
  );
  final ready = Completer<void>();
  final events = api.listen().listen((raw) {
    if (jsonDecode(raw)['event'] == 'ready') ready.complete();
  }, onError: ready.completeError);
  try {
    await ready.future.timeout(const Duration(seconds: 8));
    try {
      await call('snapshot');
      throw StateError('Uninitialized core accepted command');
    } catch (e) {
      if (!e.toString().contains('核心尚未启动')) rethrow;
    }
    if (args.contains('--offline-startup')) await offlineStartup();
  } finally {
    await call('detach');
    await events.cancel().timeout(const Duration(seconds: 5));
    RustLib.dispose();
  }
  stdout.writeln('Native bridge checks passed');
}
