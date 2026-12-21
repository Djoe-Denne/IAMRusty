<?php
$config = [
    'workforce' => [
        'exampleauth:StaticSource',
        'uid' => ['alex'],
        'mail' => [getenv('WORK_TEST_MAIL') ?: 'alex@example.invalid'],
        // A signed assertion larger than the JSON ingress budget. The relying
        // party must continue to derive identity from the persistent NameID.
        'eduPersonEntitlement' => array_map(
            static fn (int $i): string => 'urn:example:group:' . str_repeat('g', 180) . ':' . $i,
            range(1, 80)
        ),
    ],
];
