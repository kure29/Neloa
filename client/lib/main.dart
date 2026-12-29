import 'dart:async';
import 'package:material_ui/material_ui.dart';
import 'package:desktop_drop/desktop_drop.dart';
import 'package:flutter/rendering.dart' show RenderMetaData;
import 'package:flutter/gestures.dart' show HitTestResult;
import 'session.dart';
import 'devices.dart';
import 'decisions.dart';
import 'records.dart';
import 'settings.dart';

void main() {
  WidgetsFlutterBinding.ensureInitialized();
  final session = Session();
  runApp(Neloa(session));
  unawaited(session.start());
}

class Neloa extends StatefulWidget {
  const Neloa(this.session, {super.key});
  final Session session;
  @override
  State<Neloa> createState() => _NeloaState();
}

class _NeloaState extends State<Neloa> {
  final messenger = GlobalKey<ScaffoldMessengerState>();
  late final StreamSubscription<String> notices;
  @override
  void initState() {
    super.initState();
    notices = widget.session.messages.stream.listen((msg) {
      messenger.currentState
        ?..hideCurrentSnackBar()
        ..showSnackBar(
          SnackBar(content: Text(msg), behavior: SnackBarBehavior.floating),
        );
    });
  }

  @override
  void dispose() {
    notices.cancel();
    widget.session.dispose();
    super.dispose();
  }

  ThemeData palette(Brightness brightness) {
    final light = brightness == Brightness.light;
    final colors =
        ColorScheme.fromSeed(
          seedColor: const Color(0xff146aff),
          brightness: brightness,
        ).copyWith(
          primary: Color(light ? 0xff125fdb : 0xff98bfff),
          surface: Color(light ? 0xfff5f7fb : 0xff11141a),
          surfaceContainerLow: Color(light ? 0xffffffff : 0xff1c212a),
        );
    return ThemeData(
      useMaterial3: true,
      colorScheme: colors,
      scaffoldBackgroundColor: colors.surface,
      cardTheme: CardThemeData(
        color: colors.surfaceContainerLow,
        margin: EdgeInsets.zero,
        elevation: 0,
        shape: RoundedRectangleBorder(
          borderRadius: BorderRadius.circular(18),
          side: BorderSide(color: colors.outlineVariant.withValues(alpha: .45)),
        ),
      ),
      appBarTheme: AppBarTheme(
        backgroundColor: colors.surface,
        centerTitle: false,
        scrolledUnderElevation: 0,
      ),
      inputDecorationTheme: InputDecorationTheme(
        border: OutlineInputBorder(borderRadius: BorderRadius.circular(14)),
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final s = widget.session;
    return ValueListenableBuilder(
      valueListenable: s.theme,
      builder: (_, mode, _) => MaterialApp(
        title: 'Neloa',
        debugShowCheckedModeBanner: false,
        scaffoldMessengerKey: messenger,
        theme: palette(Brightness.light),
        darkTheme: palette(Brightness.dark),
        themeMode: mode,
        localizationsDelegates: GlobalMaterialLocalizations.delegates,
        supportedLocales: const [Locale('zh', 'CN')],
        home: Home(s),
        builder: (context, child) => ValueListenableBuilder(
          valueListenable: s.decisions,
          child: child,
          builder: (_, items, navigator) => Stack(
            children: [
              ExcludeFocus(excluding: items.isNotEmpty, child: navigator!),
              if (items.isNotEmpty) ...[
                const ModalBarrier(dismissible: false, color: Colors.black54),
                Decision(
                  s,
                  items.first,
                  items.length,
                  key: ValueKey(
                    items.first['sessionId'] ?? items.first['transferId'],
                  ),
                ),
              ],
            ],
          ),
        ),
      ),
    );
  }
}

class Home extends StatefulWidget {
  const Home(this.s, {super.key});
  final Session s;
  @override
  State<Home> createState() => _HomeState();
}

class _HomeState extends State<Home> {
  int tab = 0;
  bool dragging = false;
  String? hover;
  final selection = DeviceSelection();
  final filter = HistoryFilter();
  late final transfers = Transfers(widget.s, () => go(0));

  String? target(Offset position) {
    if (tab != 0) return null;
    final hit = HitTestResult();
    WidgetsBinding.instance.hitTestInView(
      hit,
      position,
      View.of(context).viewId,
    );
    for (final entry in hit.path) {
      if (entry.target case RenderMetaData(metaData: DeviceDropZone zone)) {
        return zone.id;
      }
    }
    return null;
  }

  bool get canDrop =>
      ModalRoute.isCurrentOf(context) == true &&
      widget.s.decisions.value.isEmpty &&
      !widget.s.busy;

  void drag(DropEventDetails details) {
    if (!canDrop) return;
    final id = target(details.globalPosition);
    if (dragging && id == hover) return;
    setState(() {
      dragging = true;
      hover = id;
    });
  }

  void leave() {
    if (!dragging) return;
    setState(() {
      dragging = false;
      hover = null;
    });
  }

  Future<void> drop(DropDoneDetails details) async {
    leave();
    if (!canDrop || details.files.isEmpty) return;
    final s = widget.s;
    final id = target(details.globalPosition);
    if (id != null && selection.id != id && s.files.isNotEmpty) {
      final peer = s.peer(id);
      if (peer == null ||
          !await confirm(
            context,
            '切换到 ${s.name(peer)}？',
            '待发送列表已有 ${s.files.length} 项。切换后将与拖入的文件一起待发送。',
          )) {
        return;
      }
      if (!mounted || !canDrop || s.peer(id) == null) return;
    }
    setState(() {
      tab = 0;
      if (id != null) selection.select(id);
    });
    await s.addPaths(details.files.map((f) => f.path));
  }

  final pages = ['设备', '传输', '记录', '设置'];
  final icons = [
    Icons.devices_rounded,
    Icons.swap_vert_rounded,
    Icons.history_rounded,
    Icons.tune_rounded,
  ];
  void go(int i) => setState(() => tab = i);
  Widget icon(int i) {
    final child = Icon(icons[i]);
    if (i != 1) return child;
    return ValueListenableBuilder(
      valueListenable: widget.s.activeCount,
      child: child,
      builder: (_, count, child) =>
          Badge.count(count: count, isLabelVisible: count > 0, child: child),
    );
  }

  @override
  Widget build(BuildContext context) {
    final s = widget.s;
    final wide = MediaQuery.sizeOf(context).width >= 760;
    final color = Theme.of(context).colorScheme;
    return ListenableBuilder(
      listenable: s,
      builder: (context, _) {
        if (!s.ready) {
          return Scaffold(
            body: Center(
              child: s.failure == null
                  ? const CircularProgressIndicator()
                  : Padding(
                      padding: const EdgeInsets.all(32),
                      child: SelectableText('启动失败\n${s.failure}'),
                    ),
            ),
          );
        }
        final page = switch (tab) {
          0 => Devices(s, () => go(1), selection, hover: hover),
          1 => transfers,
          2 => Records(s, () => go(0), filter),
          _ => Settings(s),
        };
        final body = Scaffold(
          appBar: AppBar(
            titleSpacing: wide ? 28 : 18,
            title: Text(
              pages[tab],
              style: const TextStyle(fontWeight: FontWeight.bold),
            ),
            actions: [
              if (tab == 0)
                IconButton(
                  tooltip: '重新查找设备',
                  onPressed: () => s.run(s.refresh),
                  icon: const Icon(Icons.refresh_rounded),
                ),
              if (tab != 3)
                Flexible(
                  child: TextButton.icon(
                    onPressed: () => go(3),
                    icon: Icon(
                      Icons.circle,
                      size: 9,
                      color: s.network['active'] == true
                          ? Colors.teal
                          : Colors.orange,
                    ),
                    label: Text(
                      s.local['name'],
                      overflow: TextOverflow.ellipsis,
                      maxLines: 1,
                    ),
                  ),
                ),
              const SizedBox(width: 12),
            ],
          ),
          body: SafeArea(
            top: false,
            child: Align(
              alignment: Alignment.topCenter,
              child: ConstrainedBox(
                constraints: const BoxConstraints(maxWidth: 1080),
                child: Padding(
                  padding: EdgeInsets.symmetric(horizontal: wide ? 28 : 16),
                  child: page,
                ),
              ),
            ),
          ),
          bottomNavigationBar: wide
              ? null
              : NavigationBar(
                  selectedIndex: tab,
                  onDestinationSelected: go,
                  destinations: [
                    for (final (i, label) in pages.indexed)
                      NavigationDestination(icon: icon(i), label: label),
                  ],
                ),
        );
        final shell = wide
            ? Scaffold(
                body: Row(
                  children: [
                    NavigationRail(
                      backgroundColor: color.surfaceContainerLow,
                      extended: MediaQuery.sizeOf(context).width > 980,
                      minExtendedWidth: 184,
                      leading: Padding(
                        padding: const EdgeInsets.symmetric(vertical: 24),
                        child: Row(
                          mainAxisSize: MainAxisSize.min,
                          children: [
                            Icon(
                              Icons.wifi_tethering_rounded,
                              color: color.primary,
                              size: 30,
                            ),
                            if (MediaQuery.sizeOf(context).width > 980)
                              const Text(
                                '  Neloa',
                                style: TextStyle(
                                  fontSize: 21,
                                  fontWeight: FontWeight.w700,
                                ),
                              ),
                          ],
                        ),
                      ),
                      selectedIndex: tab,
                      onDestinationSelected: go,
                      destinations: [
                        for (final (i, label) in pages.indexed)
                          NavigationRailDestination(
                            icon: icon(i),
                            label: Text(label),
                          ),
                      ],
                    ),
                    Expanded(child: body),
                  ],
                ),
              )
            : body;
        if (!desktop) return shell;
        return DropTarget(
          onDragEntered: drag,
          onDragUpdated: drag,
          onDragExited: (_) => leave(),
          onDragDone: (details) => s.run(() => drop(details)),
          child: Stack(
            children: [
              shell,
              if (dragging)
                Positioned(
                  bottom: 20,
                  left: 12,
                  right: 12,
                  child: IgnorePointer(
                    child: Center(
                      child: Card(
                        color: color.primaryContainer,
                        child: Padding(
                          padding: const EdgeInsets.all(16),
                          child: Text(
                            hover == null || s.peer(hover!) == null
                                ? '松开以添加到待发送列表'
                                : '松开以选择 ${s.name(s.peer(hover!)!)}，确认后发送',
                            maxLines: 2,
                            overflow: TextOverflow.ellipsis,
                          ),
                        ),
                      ),
                    ),
                  ),
                ),
            ],
          ),
        );
      },
    );
  }
}
