import 'dart:convert';
import 'dart:typed_data';

enum MessageStatus {
  queued,
  sent,
  delivered,
  received;

  static MessageStatus parse(String s) =>
      MessageStatus.values.firstWhere((v) => v.name == s, orElse: () => MessageStatus.queued);
}

Uint8List? _bytes(Object? b64) => b64 is String && b64.isNotEmpty ? base64Decode(b64) : null;

class Me {
  Me({
    required this.id,
    required this.name,
    required this.about,
    required this.avatar,
    required this.card,
    required this.channelOwner,
    this.channelKey,
  });
  factory Me.fromJson(Map<String, dynamic> j) => Me(
    id: j['id'] as String,
    name: j['name'] as String?,
    about: (j['about'] as String?) ?? '',
    avatar: _bytes(j['avatar']),
    card: j['card'] as String,
    channelOwner: (j['channel_owner'] as bool?) ?? false,
  );

  final String id;
  final String? name;
  final String about;

  /// Small JPEG, or null.
  final Uint8List? avatar;

  /// Text for our QR code.
  final String card;

  /// This device holds the key of the update channel.
  final bool channelOwner;

  /// Public half of a channel key made on this device, if any.
  final String? channelKey;
}

class Contact {
  Contact({
    required this.id,
    required this.name,
    required this.safetyNumber,
    this.about = '',
    this.avatar,
    this.request = false,
    this.last,
  });
  factory Contact.fromJson(Map<String, dynamic> j) => Contact(
    id: j['id'] as String,
    name: j['name'] as String,
    safetyNumber: j['safety_number'] as String,
    about: (j['about'] as String?) ?? '',
    avatar: _bytes(j['avatar']),
    request: (j['request'] as bool?) ?? false,
    last: j['last'] == null ? null : ChatMessage.fromJson(j['last'] as Map<String, dynamic>),
  );

  final String id;
  final String name;
  final String about;
  final Uint8List? avatar;

  /// They wrote to us first and we have not answered or accepted yet.
  final bool request;

  /// Newest message, for the chat list.
  final ChatMessage? last;

  /// 60 digits both people see identically; compare them in person.
  final String safetyNumber;
}

class GroupMember {
  GroupMember(this.id, this.name);
  final String id;
  final String name;
}

class Group {
  Group({
    required this.id,
    required this.name,
    required this.owner,
    required this.mine,
    required this.members,
    this.last,
  });
  factory Group.fromJson(Map<String, dynamic> j) => Group(
    id: j['id'] as String,
    name: j['name'] as String,
    owner: j['owner'] as String,
    mine: j['mine'] as bool,
    members: [
      for (final m in j['members'] as List) GroupMember(m['id'] as String, m['name'] as String),
    ],
    last: j['last'] == null ? null : ChatMessage.fromJson(j['last'] as Map<String, dynamic>),
  );

  final String id;
  final String name;
  final String owner;

  /// We created it, so we can add people.
  final bool mine;
  final List<GroupMember> members;
  final ChatMessage? last;

  String nameOf(String id) =>
      members.firstWhere((m) => m.id == id, orElse: () => GroupMember(id, '?')).name;
}

class ChannelPost {
  ChannelPost({required this.seq, required this.at, required this.text});
  factory ChannelPost.fromJson(Map<String, dynamic> j) => ChannelPost(
    seq: j['seq'] as int,
    at: DateTime.fromMillisecondsSinceEpoch(j['at'] as int),
    text: j['text'] as String,
  );

  final int seq;
  final DateTime at;
  final String text;
}

class ChatMessage {
  ChatMessage({
    required this.id,
    required this.peer,
    required this.outgoing,
    required this.text,
    required this.at,
    required this.status,
    this.group,
  });
  factory ChatMessage.fromJson(Map<String, dynamic> j) => ChatMessage(
    id: j['id'] as int,
    peer: j['peer'] as String,
    outgoing: j['outgoing'] as bool,
    text: j['text'] as String,
    at: DateTime.fromMillisecondsSinceEpoch(j['at'] as int),
    status: MessageStatus.parse(j['status'] as String),
    group: j['group'] as String?,
  );

  final int id;

  /// The other person; in a group, the author.
  final String peer;
  final bool outgoing;
  final String text;
  final DateTime at;
  MessageStatus status;

  /// Group id for group messages.
  final String? group;
}
