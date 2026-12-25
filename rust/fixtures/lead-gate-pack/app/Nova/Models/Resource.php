<?php

namespace App\Nova\Models;

use Illuminate\Database\Eloquent\Model;

class Resource extends Model
{
    protected $fillable = ['name', 'slug', 'type', 'status'];

    public function scopeActive($query)
    {
        return $query->where('status', 'active');
    }

    public function isActive(): bool
    {
        return $this->status === 'active';
    }

    public function label(): string
    {
        return $this->name . ' (' . $this->type . ')';
    }
}
