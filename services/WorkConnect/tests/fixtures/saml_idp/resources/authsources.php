<?php
$config = [
    'workforce' => [
        'exampleauth:StaticSource',
        'uid' => ['alex'],
        'mail' => [getenv('WORK_TEST_MAIL') ?: 'alex@example.invalid'],
    ],
];
