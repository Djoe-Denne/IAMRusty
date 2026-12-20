<?php
$sp = getenv('WORK_TEST_ORIGIN') . '/work-connect/northwindsso';
$providers = [$sp];
if ($enterprise = getenv('WORK_ENTERPRISE_SP')) {
    $providers[] = $enterprise;
}
foreach ($providers as $entity) {
    $metadata[$entity] = [
        'AssertionConsumerService' => [[
            'Binding' => 'urn:oasis:names:tc:SAML:2.0:bindings:HTTP-POST',
            'Location' => $entity . '/acs',
            'index' => 0,
        ]],
        'NameIDFormat' => 'urn:oasis:names:tc:SAML:2.0:nameid-format:persistent',
    ];
}
