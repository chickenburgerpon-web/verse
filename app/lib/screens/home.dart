import 'package:material_ui/material_ui.dart';

import '../src/core.dart';
import '../src/models.dart';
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
    widget.core.startBluetooth();
  }

  @override
  Widget build(BuildContext context) {
    final core = widget.core;
    final contacts = core.contacts();
    final nearby = core.nearby;
    return Scaffold(
      appBar: AppBar(
        title: const Text('Verse'),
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
          _BluetoothBanner(core: core, nearbyCount: nearby.length),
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
    if (core.bleRunning) {
      return ListTile(
        dense: true,
        leading: Icon(Icons.bluetooth_connected, color: scheme.primary),
        title: Text(nearbyCount == 0
            ? 'Bluetooth включён, ищем устройства рядом'
            : 'Рядом устройств Verse: $nearbyCount'),
      );
    }
    return MaterialBanner(
      leading: const Icon(Icons.bluetooth_disabled),
      content: Text(core.bleProblem ?? 'Bluetooth выключен'),
      actions: [
        TextButton(onPressed: core.startBluetooth, child: const Text('Повторить')),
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
        backgroundColor: Colors.green,
        smallSize: 12,
        child: CircleAvatar(child: Text(contact.name.characters.first.toUpperCase())),
      ),
      title: Text(contact.name),
      subtitle: Text(online ? 'рядом' : 'не в зоне Bluetooth'),
      onTap: () => Navigator.push(
        context,
        MaterialPageRoute(builder: (_) => ChatScreen(core: core, contact: contact)),
      ),
    );
  }
}
