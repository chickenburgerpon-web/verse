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
    this.file,
  });
  factory ChatMessage.fromJson(Map<String, dynamic> j) => ChatMessage(
    id: j['id'] as int,
    peer: j['peer'] as String,
    outgoing: j['outgoing'] as bool,
    text: j['text'] as String,
    at: DateTime.fromMillisecondsSinceEpoch(j['at'] as int),
    status: MessageStatus.parse(j['status'] as String),
    group: j['group'] as String?,
    file: j['file'] == null ? null : FileInfo.fromJson(j['file'] as Map<String, dynamic>),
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

  /// Attached file (photo, video, document), if this is a file message.
  final FileInfo? file;

  /// One line for the chat list.
  String get preview {
    final f = file;
    if (f == null) return text;
    if (f.isImage) return '📷 Фото';
    if (f.isVideo) return '🎬 Видео';
    return '📎 ${f.name}';
  }
}

enum FileState {
  transferring,
  complete,
  failed;

  static FileState parse(String s) =>
      FileState.values.firstWhere((v) => v.name == s, orElse: () => FileState.transferring);
}

class FileInfo {
  FileInfo({
    required this.id,
    required this.name,
    required this.mime,
    required this.size,
    required this.path,
    required this.done,
    required this.total,
    required this.state,
    this.thumb,
  });
  factory FileInfo.fromJson(Map<String, dynamic> j) => FileInfo(
    id: j['id'] as String,
    name: j['name'] as String,
    mime: j['mime'] as String,
    size: j['size'] as int,
    path: j['path'] as String,
    thumb: _bytes(j['thumb']),
    done: j['done'] as int,
    total: j['total'] as int,
    state: FileState.parse(j['state'] as String),
  );

  final String id;
  final String name;
  final String mime;
  final int size;

  /// Where the file is (or will be, once it has fully arrived).
  final String path;

  /// Small JPEG preview from the sender.
  final Uint8List? thumb;

  /// Pieces sent (confirmed) or received so far, of [total].
  int done;
  final int total;
  FileState state;

  bool get isImage => mime.startsWith('image/');
  bool get isVideo => mime.startsWith('video/');
  double get progress => total == 0 ? 1 : done / total;
}

/// Progress of a file: (message id, done, total, state).
typedef FileProgress = (int, int, int, FileState);

/// The card of a phone held right next to ours (touch to exchange).
class TouchCard {
  TouchCard({
    required this.link,
    required this.peer,
    required this.name,
    this.about = '',
    this.avatar,
    this.accept = false,
    this.isContact = false,
  });
  factory TouchCard.fromJson(Map<String, dynamic> j) => TouchCard(
    link: j['link'] as int,
    peer: j['peer'] as String,
    name: j['name'] as String,
    about: (j['about'] as String?) ?? '',
    avatar: _bytes(j['avatar']),
    accept: (j['accept'] as bool?) ?? false,
    isContact: (j['is_contact'] as bool?) ?? false,
  );

  final int link;
  final String peer;
  final String name;
  final String about;
  final Uint8List? avatar;

  /// They already agreed to exchange contacts.
  final bool accept;

  /// They are in our contacts already.
  final bool isContact;
}
