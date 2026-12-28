import 'dart:ui' as ui;
import 'package:file_selector/file_selector.dart';
import 'package:flutter/foundation.dart';
import 'package:material_ui/material_ui.dart';
import 'package:qr_flutter/qr_flutter.dart';
import 'package:zxing2/qrcode.dart' as zx;
import 'session.dart';

String pairingQr(Data item, {bool opposite = false}) {
  final incoming = item['direction'] == 'incoming';
  return "neloa-pair-v1:${incoming != opposite ? 'incoming' : 'outgoing'}:${item['sessionId']}:${item['code']}";
}

String _decode((int, int, Int32List) data) {
  final source = zx.RGBLuminanceSource(data.$1, data.$2, data.$3);
  return zx.QRCodeReader()
      .decode(zx.BinaryBitmap(zx.HybridBinarizer(source)))
      .text;
}

class Decision extends StatefulWidget {
  const Decision(this.s, this.item, this.count, {super.key});
  final Session s;
  final Data item;
  final int count;
  @override
  State<Decision> createState() => _DecisionState();
}

class _DecisionState extends State<Decision> {
  bool busy = false, showCode = false;
  bool? match;
  String? problem;
  Future<void> check() async {
    setState(() {
      busy = true;
      problem = null;
    });
    try {
      final file = await openFile();
      if (file == null) return;
      if (await file.length() > 16 * 1024 * 1024) throw '图片过大';
      final codec = await ui.instantiateImageCodecWithSize(
        await ui.ImmutableBuffer.fromUint8List(await file.readAsBytes()),
        getTargetSize: (w, h) {
          if (w * h > 32000000) throw '图片分辨率过高';
          if (w <= 1024 && h <= 1024) return ui.TargetImageSize();
          return w > h
              ? ui.TargetImageSize(width: 1024)
              : ui.TargetImageSize(height: 1024);
        },
      );
      try {
        final image = (await codec.getNextFrame()).image;
        try {
          final pixels = await image.toByteData();
          final data = await compute(_decode, (
            image.width,
            image.height,
            pixels!.buffer.asInt32List(),
          ));
          if (mounted) match = data == pairingQr(widget.item, opposite: true);
        } finally {
          image.dispose();
        }
      } finally {
        codec.dispose();
      }
    } catch (_) {
      problem = '无法识别，请选择对端的二维码图片或核对六位数字。';
    } finally {
      if (mounted) setState(() => busy = false);
    }
  }

  Future<void> decide(bool yes) async {
    if (busy) return;
    setState(() => busy = true);
    try {
      await widget.s.decide(widget.item, yes);
    } catch (e) {
      problem = e.toString();
    } finally {
      if (mounted) setState(() => busy = false);
    }
  }

  @override
  Widget build(BuildContext context) {
    final d = widget.item, pair = d['sessionId'] != null;
    final title = pair ? '与 ${d['peer']['name']} 配对' : '${d['peerName']} 想发送文件';
    final files = (d['batch']?['files'] as List?)?.cast<Data>();
    final warning = Theme.of(context).colorScheme.error;
    return SafeArea(
      child: AlertDialog(
        scrollable: true,
        title: Text(title),
        content: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            if (widget.count > 1) Text('另有 ${widget.count - 1} 个请求等待处理'),
            if (pair) ...[
              const Text('核对两台设备上的六位数字，完全一致才能确认。'),
              Center(
                child: Padding(
                  padding: const EdgeInsets.symmetric(vertical: 20),
                  child: Text(
                    "${d['code'].substring(0, 3)}  ${d['code'].substring(3)}",
                    style: const TextStyle(
                      fontSize: 32,
                      fontWeight: FontWeight.bold,
                      letterSpacing: 2,
                    ),
                  ),
                ),
              ),
              Text('对端指纹  ${d['peer']['fingerprint']}'),
              if (showCode)
                Center(
                  child: QrImageView(
                    data: pairingQr(d),
                    backgroundColor: Colors.white,
                    size: 190,
                  ),
                ),
              Wrap(
                children: [
                  TextButton(
                    onPressed: () => setState(() => showCode = !showCode),
                    child: Text(showCode ? '收起二维码' : '显示二维码'),
                  ),
                  TextButton(
                    onPressed: busy ? null : check,
                    child: const Text('核对对端图片'),
                  ),
                ],
              ),
              if (match != null)
                Text(
                  match! ? '二维码一致，请确认配对' : '二维码不一致，请拒绝配对',
                  style: TextStyle(color: match! ? Colors.teal : warning),
                ),
            ] else ...[
              if (files == null) ...[
                Text(d['name'], style: Theme.of(context).textTheme.titleMedium),
                Text(bytes(d['size'])),
              ] else ...[
                Text(
                  '${files.length} 个文件，共 ${bytes(files.fold<int>(0, (n, f) => n + (f['size'] as int)))}',
                  style: Theme.of(context).textTheme.titleMedium,
                ),
                for (final file in files)
                  Text("${file['name']} · ${bytes(file['size'])}"),
              ],
              const SizedBox(height: 12),
              Text("保存至 ${d['destination']}"),
              if (d['availableBytes'] != null)
                Text("可用空间 ${bytes(d['availableBytes'])}"),
              if (d['resumable'] == true) const Text('断线后可在 30 分钟内重新发送以续传。'),
            ],
            if (problem != null)
              Text(problem!, style: TextStyle(color: warning)),
          ],
        ),
        actions: [
          TextButton(
            onPressed: busy ? null : () => decide(false),
            child: Text(files == null ? '拒绝' : '拒绝全部'),
          ),
          FilledButton(
            onPressed: busy || match == false ? null : () => decide(true),
            child: Text(
              pair
                  ? '数字一致，确认'
                  : files == null
                  ? '接收文件'
                  : '接收全部 ${files.length} 项',
            ),
          ),
        ],
      ),
    );
  }
}
