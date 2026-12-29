import 'dart:async';
import 'dart:isolate';

/// One background isolate that runs blocking engine calls in order.
class Worker {
  Worker(this.name);

  final String name;
  final _pending = <int, Completer<Object?>>{};
  Future<SendPort>? _port;
  int _next = 0;

  Future<SendPort> _start() async {
    final ready = Completer<SendPort>();
    final inbox = RawReceivePort();
    inbox.handler = (Object? message) {
      if (message is SendPort) {
        ready.complete(message);
        return;
      }
      final (id, value, error) = message as (int, Object?, Object?);
      final waiting = _pending.remove(id)!;
      error == null ? waiting.complete(value) : waiting.completeError(error);
    };
    await Isolate.spawn(_main, inbox.sendPort, debugName: name);
    return ready.future;
  }

  static void _main(SendPort home) {
    final inbox = RawReceivePort();
    inbox.handler = (Object? message) {
      final (id, work) = message as (int, Object? Function());
      try {
        home.send((id, work(), null));
      } catch (e) {
        home.send((id, null, e));
      }
    };
    home.send(inbox.sendPort);
  }

  /// [work] must only capture values that can be sent between isolates.
  Future<T> run<T>(T Function() work) async {
    final port = await (_port ??= _start());
    final id = _next++;
    final done = Completer<Object?>();
    _pending[id] = done;
    port.send((id, work));
    return await done.future as T;
  }
}
