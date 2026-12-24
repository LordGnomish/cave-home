// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 cave-home contributors

import "package:flutter/material.dart";

/// Says that this app is a mock-up on invented data, in the three languages of
/// cave-home at once, because the app cannot switch between them yet. It is on
/// the first screen before and after signing in. The sentences are also in
/// `docs/ui-language.md`.
class MockUpNote extends StatelessWidget {
  const MockUpNote({super.key});

  static const sentences = [
    "Bu bir taslak. Burada gördüğün ev uydurma, kendi evinle bağlantısı yok.",
    "Das ist ein Entwurf. Das Zuhause hier ist erfunden und nicht mit deinem verbunden.",
    "This is a mock-up. The home shown here is made up and not connected to yours.",
  ];

  @override
  Widget build(BuildContext context) {
    final colours = Theme.of(context).colorScheme;
    return Card(
      color: colours.errorContainer,
      child: Padding(
        padding: const EdgeInsets.all(12),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            for (final sentence in sentences)
              Text(sentence, style: TextStyle(color: colours.onErrorContainer)),
          ],
        ),
      ),
    );
  }
}
