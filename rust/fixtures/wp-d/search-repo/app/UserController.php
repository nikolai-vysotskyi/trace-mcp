<?php

namespace App;

#[Route('/users')]
class UserController
{
    #[Get]
    public function show(int $id): array
    {
        return ['id' => $id];
    }

    public function store(string $email): bool
    {
        return $email !== '';
    }
}

function normalize_user(string $email): string
{
    return trim($email);
}
