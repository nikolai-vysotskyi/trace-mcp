<?php

namespace App\Models\General;

use Illuminate\Database\Eloquent\Model;

class CatalogModel0 extends Model
{
    protected $fillable = ['name', 'status', 'slug'];

    public function items()
    {
        return $this->hasMany(CatalogItem::class);
    }

    public function scopeActive($query)
    {
        return $query->where('status', 'active');
    }

    public function field0_0(): array
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'group' => '0-0',
            'count' => $this->items()->count(),
        ];
    }


    public function field0_1(): array
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'group' => '0-1',
            'count' => $this->items()->count(),
        ];
    }


    public function field0_2(): array
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'group' => '0-2',
            'count' => $this->items()->count(),
        ];
    }


    public function field0_3(): array
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'group' => '0-3',
            'count' => $this->items()->count(),
        ];
    }


    public function field0_4(): array
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'group' => '0-4',
            'count' => $this->items()->count(),
        ];
    }


    public function field0_5(): array
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'group' => '0-5',
            'count' => $this->items()->count(),
        ];
    }


    public function field0_6(): array
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'group' => '0-6',
            'count' => $this->items()->count(),
        ];
    }


    public function field0_7(): array
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'group' => '0-7',
            'count' => $this->items()->count(),
        ];
    }


    public function field0_8(): array
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'group' => '0-8',
            'count' => $this->items()->count(),
        ];
    }


    public function field0_9(): array
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'group' => '0-9',
            'count' => $this->items()->count(),
        ];
    }


    public function field0_10(): array
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'group' => '0-10',
            'count' => $this->items()->count(),
        ];
    }


    public function field0_11(): array
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'group' => '0-11',
            'count' => $this->items()->count(),
        ];
    }

}
