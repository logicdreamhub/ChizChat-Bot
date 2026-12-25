<?php
// Sample data. Connect to your school's own database here instead.
declare(strict_types=1);

function open_school(): PDO
{
    $db = new PDO('sqlite:' . __DIR__ . '/school.db', options: [
        PDO::ATTR_ERRMODE => PDO::ERRMODE_EXCEPTION,
        PDO::ATTR_DEFAULT_FETCH_MODE => PDO::FETCH_ASSOC,
        PDO::ATTR_TIMEOUT => 5,
    ]);
    $db->exec("create table if not exists students (id text primary key, name text, owed real, due text);
        create table if not exists codes (hash text primary key, student text, expires integer);
        create table if not exists links (user_id text primary key, student text);
        create table if not exists tries (user_id text, at integer);
        insert or ignore into students values ('S-001', 'Maria Santos', 12500, 'January 15'), ('S-002', 'Jose Reyes', 0, 'January 15')");
    return $db;
}

/** Only a fingerprint of a code is stored, so reading the database reveals no usable code. */
function code_hash(string $code): string
{
    return hash('sha256', strtoupper(trim($code)));
}
