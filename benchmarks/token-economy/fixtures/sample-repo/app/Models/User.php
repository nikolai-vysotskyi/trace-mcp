<?php

namespace App\Models;

use App\Support\helpers;
use Illuminate\Database\Eloquent\Model;

class User extends Model
{
    public function __construct(private string $email)
    {
    }

    public function find(int $id): ?self
    {
        return $this->hydrate($this->loadRow($id));
    }

    public function save(): bool
    {
        return $this->persist($this->email);
    }

    private function loadRow(int $id): array
    {
        return ['id' => $id, 'email' => $this->email];
    }

    private function hydrate(array $row): self
    {
        return new self($row['email'] ?? '');
    }

    private function persist(string $email): bool
    {
        return $email !== '';
    }
}

enum Status: string
{
    case Active = 'active';
    case Banned = 'banned';
}

function make_user(string $email): User
{
    return new User($email);
}
