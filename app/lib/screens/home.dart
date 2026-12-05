import 'package:material_ui/material_ui.dart';

import '../src/core.dart';
import '../src/models.dart';
import '../theme.dart';
import 'add_contact.dart';
import 'channel.dart';
import 'chat.dart';
import 'net_info.dart';
import 'common.dart';
import 'group_chat.dart';
import 'my_code.dart';
import 'new_group.dart';
import 'profile.dart';

class HomeScreen extends StatefulWidget {
  const HomeScreen({super.key, required this.core});
  final VerseCore core;

  @override
  State<HomeScreen> createState() => _HomeScreenState();
}

class _HomeScreenState extends State<HomeScreen> {
  @override
  void initState() {
    super.initState();
    widget.core.startTransports();
  }

  void _newChat() {
    showModalBottomSheet<void>(
      context: context,
      builder: (ctx) => SafeArea(
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            ListTile(
              leading: const Icon(Icons.person_add),
              title: const Text('Добавить контакт'),
              onTap: () {
                Navigator.pop(ctx);
                Navigator.push(
                  context,
                  MaterialPageRoute(builder: (_) => AddContactScreen(core: widget.core)),
                );
              },
            ),
            ListTile(
              leading: const Icon(Icons.group_add),
              title: const Text('Новая группа'),
              onTap: () {
                Navigator.pop(ctx);
                Navigator.push(
                  context,
                  MaterialPageRoute(builder: (_) => NewGroupScreen(core: widget.core)),
                );
              },
            ),
          ],
        ),
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final core = widget.core;
    final me = core.me();
    final contacts = core.contacts();
    final groups = core.groups();
    final posts = core.channelHistory(limit: 1);
    final nearby = core.nearby;
    // Chats with the newest message first.
    final chats = <(DateTime, Widget)>[
      for (final c in contacts)
        (
          c.last?.at ?? DateTime.fromMillisecondsSinceEpoch(0),
          _ContactTile(core: core, contact: c, online: nearby.contains(c.id)),
        ),
      for (final g in groups)
        (g.last?.at ?? DateTime.fromMillisecondsSinceEpoch(0), _GroupTile(core: core, group: g)),
    ]..sort((a, b) => b.$1.compareTo(a.$1));
    return Scaffold(
      appBar: AppBar(
        title: const Wordmark(height: 26),
        actions: [
          IconButton(
            tooltip: 'Мой QR-код',
            icon: const Icon(Icons.qr_code),
            onPressed: () => Navigator.push(
              context,
              MaterialPageRoute(builder: (_) => MyCodeScreen(core: core)),
            ),
          ),
          Padding(
            padding: const EdgeInsets.only(right: 8),
            child: InkWell(
              customBorder: const CircleBorder(),
              onTap: () => Navigator.push(
                context,
                MaterialPageRoute(builder: (_) => ProfileScreen(core: core)),
              ),
              child: Tooltip(
                message: 'Профиль',
                child: VerseAvatar(name: me.name ?? '', image: me.avatar, radius: 16),
              ),
            ),
          ),
        ],
      ),
      body: Column(
        children: [
          _BluetoothBanner(core: core, nearbyCount: core.nearbyLocal.length),
          Expanded(
            child: ListView(
              children: [
                ListTile(
                  leading: const VerseAvatar(name: 'V', icon: Icons.campaign),
                  title: const Text(channelName, style: TextStyle(fontWeight: FontWeight.w700)),
                  subtitle: Text(
                    posts.isEmpty ? 'Новости и обновления Verse' : posts.last.text,
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                  ),
                  trailing: posts.isEmpty ? null : Text(shortTime(posts.last.at)),
                  onTap: () => Navigator.push(
                    context,
                    MaterialPageRoute(builder: (_) => ChannelScreen(core: core)),
                  ),
                ),
                const Divider(height: 1),
                if (chats.isEmpty)
                  const Padding(
                    padding: EdgeInsets.all(32),
                    child: Text(
                      'Чатов пока нет.\n\nПокажите «Мой QR-код» собеседнику или отсканируйте '
                      'его код кнопкой «+». Когда один из вас напишет, второй сразу увидит '
                      'чат у себя.',
                      textAlign: TextAlign.center,
                    ),
                  ),
                for (final c in chats) c.$2,
              ],
            ),
          ),
        ],
      ),
      floatingActionButton: FloatingActionButton(
        tooltip: 'Новый чат',
        onPressed: _newChat,
        child: const Icon(Icons.edit),
      ),
    );
  }
}

class _BluetoothBanner extends StatelessWidget {
  const _BluetoothBanner({required this.core, required this.nearbyCount});
  final VerseCore core;
  final int nearbyCount;

  @override
  Widget build(BuildContext context) {
    final scheme = Theme.of(context).colorScheme;
    final status = core.transportStatus;
    final working = [
      for (final e in status.entries)
        if (e.value == null) e.key,
    ];
    final broken = {
      for (final e in status.entries)
        if (e.value != null) e.key: e.value!,
    };
    return Column(
      children: [
        if (working.isNotEmpty)
          ListTile(
            dense: true,
            leading: Icon(Icons.wifi_tethering, color: scheme.primary),
            title: Text(
              nearbyCount == 0
                  ? 'Ищем устройства рядом: ${working.join(', ')}'
                  : 'Рядом устройств Verse: $nearbyCount',
            ),
          ),
        if (core.net case final net?)
          ListTile(
            dense: true,
            onTap: () => showNetInfo(context, core),
            trailing: const Icon(Icons.info_outline, size: 18),
            leading: Icon(net.online ? Icons.public : Icons.public_off, color: scheme.primary),
            title: Text(
              !net.online
                  ? 'Интернет: подключаемся…'
                  : net.reachable
                  ? 'Интернет: в сети'
                  : 'Интернет: в сети, ищем ретранслятор…',
            ),
          ),
        if (core.vpnHint)
          MaterialBanner(
            leading: const Icon(Icons.vpn_lock),
            content: const Text(
              'Включён VPN: он может скрывать устройства в вашей Wi‑Fi сети. '
              'Включите в настройках VPN «Доступ к локальной сети» (Allow LAN) или выключите VPN.',
            ),
            actions: [TextButton(onPressed: core.startTransports, child: const Text('Понятно'))],
          ),
        for (final e in broken.entries)
          MaterialBanner(
            leading: const Icon(Icons.portable_wifi_off),
            content: Text('${e.key}: ${e.value}'),
            actions: [TextButton(onPressed: core.startTransports, child: const Text('Повторить'))],
          ),
      ],
    );
  }
}

class _ContactTile extends StatelessWidget {
  const _ContactTile({required this.core, required this.contact, required this.online});
  final VerseCore core;
  final Contact contact;
  final bool online;

  @override
  Widget build(BuildContext context) {
    final last = contact.last;
    return ListTile(
      leading: Badge(
        isLabelVisible: online,
        backgroundColor: Theme.of(context).colorScheme.onSurface,
        smallSize: 12,
        child: VerseAvatar(name: contact.name, image: contact.avatar),
      ),
      title: Text(contact.name),
      subtitle: Text(
        contact.request
            ? 'Новый запрос: ${last?.preview ?? ''}'
            : last == null
            ? (online ? 'на связи' : 'нет сообщений')
            : '${last.outgoing ? 'Вы: ' : ''}${last.preview}',
        maxLines: 1,
        overflow: TextOverflow.ellipsis,
        style: contact.request ? const TextStyle(fontWeight: FontWeight.w700) : null,
      ),
      trailing: last == null ? null : Text(shortTime(last.at)),
      onTap: () => Navigator.push(
        context,
        MaterialPageRoute(
          builder: (_) => ChatScreen(core: core, contact: contact),
        ),
      ),
    );
  }
}

class _GroupTile extends StatelessWidget {
  const _GroupTile({required this.core, required this.group});
  final VerseCore core;
  final Group group;

  @override
  Widget build(BuildContext context) {
    final last = group.last;
    return ListTile(
      leading: VerseAvatar(name: group.name, icon: Icons.group),
      title: Text(group.name),
      subtitle: Text(
        last == null
            ? 'участников: ${group.members.length}'
            : '${last.outgoing ? 'Вы' : group.nameOf(last.peer)}: ${last.preview}',
        maxLines: 1,
        overflow: TextOverflow.ellipsis,
      ),
      trailing: last == null ? null : Text(shortTime(last.at)),
      onTap: () => Navigator.push(
        context,
        MaterialPageRoute(
          builder: (_) => GroupChatScreen(core: core, groupId: group.id),
        ),
      ),
    );
  }
}
