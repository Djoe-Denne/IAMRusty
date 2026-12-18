<?php
$metadata['https://sso.example.org/idp'] = [
    'host' => '__DEFAULT__',
    'privatekey' => 'idp.key',
    'certificate' => 'idp.crt',
    'auth' => 'workforce',
    'saml20.sign.assertion' => true,
    'saml20.sign.response' => true,
    'authproc' => [
        15 => ['class' => 'saml:PersistentNameID', 'identifyingAttribute' => 'uid'],
    ],
];
