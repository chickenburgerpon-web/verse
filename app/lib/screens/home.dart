import 'package:material_ui/material_ui.dart';

import '../src/core.dart';
import '../src/models.dart';
import '../theme.dart';
import 'add_contact.dart';
import 'chat.dart';
import 'my_code.dart';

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

  @override
  Widget build(BuildContext context) {
    final core = widget.core;
    final contacts = core.contacts();
    final nearby = core.nearby;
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
        ],
      ),
      body: Column(
        children: [
          _BluetoothBanner(core: core, nearbyCount: core.nearbyLocal.length),
          Expanded(
            child: contacts.isEmpty
                ? const Center(
                    child: Padding(
                      padding: EdgeInsets.all(32),
                      child: Text(
                        'Контактов пока нет.\n\nОткройте «Мой QR-код» на одном телефоне '
                        'и отсканируйте его кнопкой «+» на другом. Потом наоборот.',
                        textAlign: TextAlign.center,
                      ),
                    ),
                  )
                : ListView.builder(
                    itemCount: contacts.length,
                    itemBuilder: (context, i) => _ContactTile(
                      core: core,
                      contact: contacts[i],
                      online: nearby.contains(contacts[i].id),
                    ),
                  ),
          ),
        ],
      ),
      floatingActionButton: FloatingActionButton(
        tooltip: 'Добавить контакт',
        onPressed: () => Navigator.push(
          context,
          MaterialPageRoute(builder: (_) => AddContactScreen(core: core)),
        ),
        child: const Icon(Icons.person_add),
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
    return ListTile(
      leading: Badge(
        isLabelVisible: online,
        backgroundColor: Theme.of(context).colorScheme.onSurface,
        smallSize: 12,
        child: CircleAvatar(
          backgroundColor: Theme.of(context).colorScheme.surfaceContainerHighest,
          foregroundColor: Theme.of(context).colorScheme.onSurface,
          child: Text(
            contact.name.characters.first.toUpperCase(),
            style: const TextStyle(fontWeight: FontWeight.w900),
          ),
        ),
      ),
      title: Text(contact.name),
      subtitle: Text(online ? 'рядом' : 'не рядом'),
      onTap: () => Navigator.push(
        context,
        MaterialPageRoute(
          builder: (_) => ChatScreen(core: core, contact: contact),
        ),
      ),
    );
  }
}
