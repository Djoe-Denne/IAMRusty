<?php
$config['baseurlpath'] = getenv('WORK_TEST_BASE');
$config['secretsalt'] = getenv('SSP_SECRET_SALT');
$config['enable.saml20-idp'] = true;
$config['module.enable']['exampleauth'] = true;
$config['metadata.sign.enable'] = true;
$config['metadata.sign.privatekey'] = 'idp.key';
$config['metadata.sign.certificate'] = 'idp.crt';
