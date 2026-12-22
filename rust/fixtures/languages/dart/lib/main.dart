import 'package:flutter/material.dart';
import 'dart:async';
export 'src/public_api.dart' show Widget;
part 'src/part_file.dart';
part of 'src/library.dart';

typedef Callback = void Function(int x);

abstract class BaseService {
  static const int maxRetries = 3;
  final String name = 'base';

  void init();

  int get size => 0;
  set size(int value) {}

  void run() {}
}

class UserRepository extends BaseService with Logging implements Repository {
  @override
  void run() {
    load();
  }

  Future<String> loadName() async {
    return '';
  }

  factory UserRepository.create() => UserRepository._();

  UserRepository._();
}

mixin Printable on BaseService {
  void printInfo() {
    init();
  }
}

enum Color { red, green }

extension StringExt on String {
  int get length2 => 0;
}

class Config extends BaseService {
  void init() {}
}

const maxItems = 100;
final String appName = 'MyApp';
var globalCounter = 0;

void fetchData() async {
  load();
}

String get currentName => _name;
set currentName(String value) {}

mixin Logging {}
class Repository {}
