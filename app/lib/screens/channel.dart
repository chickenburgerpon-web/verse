import 'dart:async';

import 'package:material_ui/material_ui.dart';

import '../src/core.dart';
import '../src/models.dart';
import '../theme.dart';
import 'common.dart';

/// Name of the update channel in the chat list.
const channelName = 'Verse · Обновления';

/// The update channel: everyone reads it, only the creator writes.
class ChannelScreen extends StatefulWidget {
  const ChannelScreen({super.key, required this.core});
  final VerseCore core;

  @override
  State<ChannelScreen> createState() => _ChannelScreenState();
}

class _ChannelScreenState extends State<ChannelScreen> {
  final _input = TextEditingController();
  late List<ChannelPost> _posts;
  late final StreamSubscription<ChannelPost> _sub;

  @override
  void initState() {
    super.initState();
    _posts = widget.core.channelHistory();
    _sub = widget.core.channelPosts.listen(
      (_) => setState(() => _posts = widget.core.channelHistory()),
    );
  }

  void _post() {
    final text = _input.text.trim();
    if (text.isEmpty) return;
    try {
      widget.core.postToChannel(text);
      _input.clear();
    } on VerseException catch (e) {
      showError(context, e);
    }
  }

  @override
  Widget build(BuildContext context) {
    final owner = widget.core.me().channelOwner;
    final scheme = Theme.of(context).colorScheme;
    return Scaffold(
      appBar: AppBar(
        titleSpacing: 0,
        title: Row(
          children: [
            const VerseAvatar(name: 'V', icon: Icons.campaign, radius: 18),
            const SizedBox(width: 10),
            Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                const Text(channelName),
                Text('канал, пишет только создатель', style: Theme.of(context).textTheme.bodySmall),
              ],
            ),
          ],
        ),
      ),
      body: Column(
        children: [
          Expanded(
            child: _posts.isEmpty
                ? const Center(
                    child: Padding(
                      padding: EdgeInsets.all(32),
                      child: Text(
                        'Здесь появятся новости и обновления Verse. Они приходят от других '
                        'устройств Verse, которые вы встречаете, без сервера.',
                        textAlign: TextAlign.center,
                      ),
                    ),
                  )
                : ListView.builder(
                    reverse: true,
                    padding: const EdgeInsets.all(12),
                    itemCount: _posts.length,
                    itemBuilder: (context, i) {
                      final p = _posts[_posts.length - 1 - i];
                      return Container(
                        margin: const EdgeInsets.symmetric(vertical: 6),
                        padding: const EdgeInsets.all(14),
                        decoration: BoxDecoration(
                          color: scheme.surfaceContainerHighest,
                          borderRadius: BorderRadius.circular(16),
                        ),
                        child: Column(
                          crossAxisAlignment: CrossAxisAlignment.start,
                          children: [
                            Shimmer(
                              child: Text(
                                'VERSE',
                                style: TextStyle(
                                  fontWeight: FontWeight.w900,
                                  letterSpacing: 2,
                                  color: scheme.onSurface,
                                ),
                              ),
                            ),
                            const SizedBox(height: 6),
                            Text(p.text, style: const TextStyle(fontSize: 16)),
                            const SizedBox(height: 6),
                            Text(fullTime(p.at), style: Theme.of(context).textTheme.labelSmall),
                          ],
                        ),
                      );
                    },
                  ),
          ),
          if (owner) Composer(controller: _input, onSend: _post, hint: 'Пост для всех'),
        ],
      ),
    );
  }

  @override
  void dispose() {
    _sub.cancel();
    _input.dispose();
    super.dispose();
  }
}
