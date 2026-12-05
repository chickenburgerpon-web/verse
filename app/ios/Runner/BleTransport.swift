import CoreBluetooth
import Flutter
import Foundation

/// Bluetooth LE transport for Verse on iOS.
///
/// Mirrors the Android module: the phone is both a peripheral (advertises the
/// Verse service) and a central (scans for it and connects). Bytes are
/// opaque here; encryption, fragmentation and retries live in the Rust core.
/// Central -> peripheral bytes are characteristic writes, peripheral ->
/// central bytes are notifications. Everything runs on the main queue.
final class BleTransport: NSObject, FlutterStreamHandler {
  static let serviceUUID = CBUUID(string: "6A5E0001-8C1D-4F2A-9B3E-5D0C7E1A2B3C")
  static let dataUUID = CBUUID(string: "6A5E0002-8C1D-4F2A-9B3E-5D0C7E1A2B3C")
  private static let reconnectBackoff: TimeInterval = 5

  private var sink: FlutterEventSink?
  private var central: CBCentralManager?
  private var peripheralManager: CBPeripheralManager?
  private var dataChar: CBMutableCharacteristic?
  private var serviceAdded = false
  private var running = false
  private var pendingStart: FlutterResult?
  private var nextLink = 1

  /// One connection to a neighbour, in either role.
  private final class Link {
    let id: Int
    var mtu: Int
    var queue: [Data] = []
    var busy = false
    // Central role: we connected to their peripheral.
    var peripheral: CBPeripheral?
    var characteristic: CBCharacteristic?
    var up = false
    // Peripheral role: they connected to us.
    var centralPeer: CBCentral?

    init(id: Int, mtu: Int) {
      self.id = id
      self.mtu = mtu
    }
  }

  private var links: [Int: Link] = [:]
  private var byPeripheral: [UUID: Link] = [:]
  private var byCentral: [UUID: Link] = [:]
  private var lastAttempt: [UUID: Date] = [:]

  // MARK: Flutter

  func register(messenger: FlutterBinaryMessenger) {
    FlutterEventChannel(name: "verse/ble/events", binaryMessenger: messenger).setStreamHandler(self)
    FlutterMethodChannel(name: "verse/ble", binaryMessenger: messenger).setMethodCallHandler {
      [weak self] call, result in
      self?.handle(call, result: result)
    }
  }

  func onListen(withArguments arguments: Any?, eventSink events: @escaping FlutterEventSink) -> FlutterError? {
    sink = events
    return nil
  }

  func onCancel(withArguments arguments: Any?) -> FlutterError? {
    sink = nil
    return nil
  }

  private func emit(_ event: [String: Any?]) {
    let clean = event.mapValues { $0 ?? NSNull() }
    DispatchQueue.main.async { self.sink?(clean) }
  }

  private func handle(_ call: FlutterMethodCall, result: @escaping FlutterResult) {
    let args = call.arguments as? [String: Any]
    switch call.method {
    case "start":
      start(result)
    case "stop":
      stop()
      result(nil)
    case "send":
      if let id = args?["link"] as? Int, let data = args?["data"] as? FlutterStandardTypedData,
         let link = links[id] {
        link.queue.append(data.data)
        pump(link)
      }
      result(nil)
    case "proximity":
      setProximity((args?["on"] as? Bool) ?? false)
      result(nil)
    case "disconnect":
      if let id = args?["link"] as? Int, let link = links[id] { drop(link) }
      result(nil)
    default:
      result(FlutterMethodNotImplemented)
    }
  }

  // MARK: Lifecycle

  private func start(_ result: @escaping FlutterResult) {
    running = true
    if central == nil {
      // Creating the managers shows the system Bluetooth permission prompt.
      pendingStart = result
      central = CBCentralManager(delegate: self, queue: .main)
      peripheralManager = CBPeripheralManager(delegate: self, queue: .main)
      return
    }
    reportStart(result)
  }

  private func reportStart(_ result: FlutterResult) {
    switch central?.state {
    case .poweredOn:
      startRadio()
      result(nil)
    case .unauthorized:
      result(FlutterError(code: "no_permission",
                          message: "Разрешите Verse доступ к Bluetooth в Настройках", details: nil))
    case .unsupported:
      result(FlutterError(code: "no_ble", message: "На этом устройстве нет Bluetooth LE", details: nil))
    default:
      result(FlutterError(code: "ble_off", message: "Включите Bluetooth", details: nil))
    }
  }

  // MARK: Proximity (touch to exchange contacts)

  private var rssiTimer: Timer?

  /// While on (the app is in the foreground), report the signal strength of
  /// every connected neighbour a few times a second. Phones held back to
  /// back read about -30 dBm; a metre apart, -60 or weaker.
  private func setProximity(_ on: Bool) {
    rssiTimer?.invalidate()
    rssiTimer = nil
    guard on else { return }
    rssiTimer = Timer.scheduledTimer(withTimeInterval: 0.4, repeats: true) { [weak self] _ in
      guard let self else { return }
      for link in self.links.values where link.up {
        if let p = link.peripheral, p.state == .connected { p.readRSSI() }
      }
    }
  }

  private func stop() {
    setProximity(false)
    running = false
    central?.stopScan()
    peripheralManager?.stopAdvertising()
    for link in Array(links.values) { drop(link) }
  }

  private func startRadio() {
    guard running else { return }
    if central?.state == .poweredOn, central?.isScanning == false {
      central?.scanForPeripherals(withServices: [Self.serviceUUID],
                                  options: [CBCentralManagerScanOptionAllowDuplicatesKey: false])
    }
    if peripheralManager?.state == .poweredOn {
      if !serviceAdded {
        let c = CBMutableCharacteristic(type: Self.dataUUID,
                                        properties: [.write, .notify],
                                        value: nil,
                                        permissions: [.writeable])
        let service = CBMutableService(type: Self.serviceUUID, primary: true)
        service.characteristics = [c]
        dataChar = c
        serviceAdded = true
        peripheralManager?.add(service)
      } else if peripheralManager?.isAdvertising == false {
        advertise()
      }
    }
    emit(["type": "state", "on": true, "reason": nil])
  }

  private func advertise() {
    peripheralManager?.startAdvertising([CBAdvertisementDataServiceUUIDsKey: [Self.serviceUUID]])
  }

  // MARK: Links

  private func newLink(mtu: Int) -> Link {
    let link = Link(id: nextLink, mtu: mtu)
    nextLink += 1
    links[link.id] = link
    return link
  }

  private func pump(_ link: Link) {
    while !link.busy, let next = link.queue.first {
      if let p = link.peripheral, let c = link.characteristic {
        p.writeValue(next, for: c, type: .withResponse)
        link.queue.removeFirst()
        link.busy = true
      } else if let peer = link.centralPeer, let c = dataChar {
        if peripheralManager?.updateValue(next, for: c, onSubscribedCentrals: [peer]) == true {
          link.queue.removeFirst()
        } else {
          // Queue full; peripheralManagerIsReady(toUpdateSubscribers:) resumes.
          return
        }
      } else {
        return
      }
    }
  }

  private func drop(_ link: Link) {
    guard links.removeValue(forKey: link.id) != nil else { return }
    if let p = link.peripheral {
      byPeripheral.removeValue(forKey: p.identifier)
      central?.cancelPeripheralConnection(p)
    }
    if let c = link.centralPeer {
      byCentral.removeValue(forKey: c.identifier)
    }
    emit(["type": "down", "link": link.id])
  }
}

// MARK: Central role

extension BleTransport: CBCentralManagerDelegate, CBPeripheralDelegate {
  func centralManagerDidUpdateState(_ central: CBCentralManager) {
    if let result = pendingStart, central.state != .unknown, central.state != .resetting {
      pendingStart = nil
      reportStart(result)
      return
    }
    if central.state == .poweredOn {
      startRadio()
    } else if central.state == .poweredOff {
      for link in Array(links.values) { drop(link) }
      emit(["type": "state", "on": false, "reason": "Bluetooth выключен"])
    }
  }

  func centralManager(_ central: CBCentralManager, didDiscover peripheral: CBPeripheral,
                      advertisementData: [String: Any], rssi RSSI: NSNumber) {
    guard running, byPeripheral[peripheral.identifier] == nil else { return }
    if let last = lastAttempt[peripheral.identifier],
       Date().timeIntervalSince(last) < Self.reconnectBackoff { return }
    lastAttempt[peripheral.identifier] = Date()
    let link = newLink(mtu: 20)
    link.peripheral = peripheral
    byPeripheral[peripheral.identifier] = link
    peripheral.delegate = self
    central.connect(peripheral, options: nil)
  }

  func centralManager(_ central: CBCentralManager, didConnect peripheral: CBPeripheral) {
    peripheral.discoverServices([Self.serviceUUID])
  }

  func centralManager(_ central: CBCentralManager, didFailToConnect peripheral: CBPeripheral, error: Error?) {
    if let link = byPeripheral[peripheral.identifier] { drop(link) }
  }

  func centralManager(_ central: CBCentralManager, didDisconnectPeripheral peripheral: CBPeripheral,
                      error: Error?) {
    if let link = byPeripheral[peripheral.identifier] { drop(link) }
  }

  func peripheral(_ peripheral: CBPeripheral, didDiscoverServices error: Error?) {
    guard let service = peripheral.services?.first(where: { $0.uuid == Self.serviceUUID }) else {
      if let link = byPeripheral[peripheral.identifier] { drop(link) }
      return
    }
    peripheral.discoverCharacteristics([Self.dataUUID], for: service)
  }

  func peripheral(_ peripheral: CBPeripheral, didDiscoverCharacteristicsFor service: CBService,
                  error: Error?) {
    guard let link = byPeripheral[peripheral.identifier] else { return }
    guard let c = service.characteristics?.first(where: { $0.uuid == Self.dataUUID }) else {
      drop(link)
      return
    }
    link.characteristic = c
    peripheral.setNotifyValue(true, for: c)
  }

  func peripheral(_ peripheral: CBPeripheral, didUpdateNotificationStateFor characteristic: CBCharacteristic,
                  error: Error?) {
    guard let link = byPeripheral[peripheral.identifier] else { return }
    if error != nil || !characteristic.isNotifying {
      drop(link)
      return
    }
    if !link.up {
      link.up = true
      // Largest single write that fits one ATT packet.
      link.mtu = peripheral.maximumWriteValueLength(for: .withoutResponse)
      emit(["type": "up", "link": link.id, "mtu": link.mtu, "initiator": true])
    }
  }

  func peripheral(_ peripheral: CBPeripheral, didUpdateValueFor characteristic: CBCharacteristic,
                  error: Error?) {
    guard let link = byPeripheral[peripheral.identifier], let value = characteristic.value else { return }
    emit(["type": "data", "link": link.id, "data": FlutterStandardTypedData(bytes: value)])
  }

  func peripheral(_ peripheral: CBPeripheral, didReadRSSI RSSI: NSNumber, error: Error?) {
    guard error == nil, rssiTimer != nil, let link = byPeripheral[peripheral.identifier] else { return }
    // 127 means "not available".
    let v = RSSI.intValue
    if v < 0 { emit(["type": "rssi", "link": link.id, "rssi": v]) }
  }

  func peripheral(_ peripheral: CBPeripheral, didWriteValueFor characteristic: CBCharacteristic,
                  error: Error?) {
    guard let link = byPeripheral[peripheral.identifier] else { return }
    link.busy = false
    pump(link)
  }
}

// MARK: Peripheral role

extension BleTransport: CBPeripheralManagerDelegate {
  func peripheralManagerDidUpdateState(_ peripheral: CBPeripheralManager) {
    if peripheral.state == .poweredOn {
      startRadio()
    } else {
      serviceAdded = false
      dataChar = nil
    }
  }

  func peripheralManager(_ peripheral: CBPeripheralManager, didAdd service: CBService, error: Error?) {
    if error == nil { advertise() }
  }

  func peripheralManager(_ peripheral: CBPeripheralManager, central: CBCentral,
                         didSubscribeTo characteristic: CBCharacteristic) {
    guard byCentral[central.identifier] == nil else { return }
    let link = newLink(mtu: central.maximumUpdateValueLength)
    link.centralPeer = central
    byCentral[central.identifier] = link
    emit(["type": "up", "link": link.id, "mtu": link.mtu, "initiator": false])
  }

  func peripheralManager(_ peripheral: CBPeripheralManager, central: CBCentral,
                         didUnsubscribeFrom characteristic: CBCharacteristic) {
    if let link = byCentral[central.identifier] { drop(link) }
  }

  func peripheralManager(_ peripheral: CBPeripheralManager, didReceiveWrite requests: [CBATTRequest]) {
    for r in requests {
      if let link = byCentral[r.central.identifier], let value = r.value {
        emit(["type": "data", "link": link.id, "data": FlutterStandardTypedData(bytes: value)])
      }
    }
    if let first = requests.first {
      peripheral.respond(to: first, withResult: .success)
    }
  }

  func peripheralManagerIsReady(toUpdateSubscribers peripheral: CBPeripheralManager) {
    for link in links.values where link.centralPeer != nil {
      pump(link)
    }
  }
}
