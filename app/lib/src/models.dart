enum MessageStatus {
  queued,
  sent,
  delivered,
  received;

  static MessageStatus parse(String s) =>
      MessageStatus.values.firstWhere((v) => v.name == s, orElse: () => MessageStatus.queued);
}

class Me {
  Me({required this.id, required this.name, required this.card});
  factory Me.fromJson(Map<String, dynamic> j) =>
      Me(id: j['id'] as String, name: j['name'] as String?, card: j['card'] as String);

  final String id;
  final String? name;

  /// Text for our QR code.
  final String card;
}

class Contact {
  Contact({required this.id, required this.name, required this.safetyNumber});
  factory Contact.fromJson(Map<String, dynamic> j) => Contact(
        id: j['id'] as String,
        name: j['name'] as String,
        safetyNumber: j['safety_number'] as String,
      );

  final String id;
  final String name;

  /// 60 digits both people see identically; compare them in person.
  final String safetyNumber;
}

class ChatMessage {
  ChatMessage({
    required this.id,
    required this.peer,
    required this.outgoing,
    required this.text,
    required this.at,
    required this.status,
  });
  factory ChatMessage.fromJson(Map<String, dynamic> j) => ChatMessage(
        id: j['id'] as int,
        peer: j['peer'] as String,
        outgoing: j['outgoing'] as bool,
        text: j['text'] as String,
        at: DateTime.fromMillisecondsSinceEpoch(j['at'] as int),
        status: MessageStatus.parse(j['status'] as String),
      );

  final int id;
  final String peer;
  final bool outgoing;
  final String text;
  final DateTime at;
  MessageStatus status;
}
