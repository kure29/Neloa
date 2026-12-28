// Connect to the actual dynamic library without initializing discovery or touching credentials.
import 'dart:convert';
import 'dart:io';
import 'package:flutter_rust_bridge/flutter_rust_bridge_for_generated.dart'
    show ExternalLibrary;
import 'package:neloa/bridge/frb_generated.dart';
import 'package:neloa/bridge/api.dart' as api;

Future<void> main(List<String> args) async {
  await RustLib.init(
    externalLibrary: ExternalLibrary.open(File(args.single).absolute.path),
  );
  final result = await api.listen().first.timeout(const Duration(seconds: 8));
  if (jsonDecode(result)['event'] != 'ready') {
    throw StateError('Missing ready event');
  }
  try {
    await api.command(request: '{"op":"snapshot"}');
    throw StateError('Uninitialized core accepted command');
  } catch (e) {
    if (!e.toString().contains('核心尚未启动')) rethrow;
  }
  stdout.writeln('Native stream and command round trip passed');
  RustLib.dispose();
}
