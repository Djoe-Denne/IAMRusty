<?php
$sp = getenv('WORK_TEST_ORIGIN') . '/work-connect/northwindsso';
$metadata[$sp] = [
    'AssertionConsumerService' => [[
        'Binding' => 'urn:oasis:names:tc:SAML:2.0:bindings:HTTP-POST',
        'Location' => $sp . '/acs',
        'index' => 0,
    ]],
    'NameIDFormat' => 'urn:oasis:names:tc:SAML:2.0:nameid-format:persistent',
];
