<?php

namespace App\Models\General;

use Illuminate\Database\Eloquent\Model;

class CatalogModel4 extends Model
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

    public function field4_0(): array
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'group' => '4-0',
            'count' => $this->items()->count(),
        ];
    }


    public function field4_1(): array
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'group' => '4-1',
            'count' => $this->items()->count(),
        ];
    }


    public function field4_2(): array
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'group' => '4-2',
            'count' => $this->items()->count(),
        ];
    }


    public function field4_3(): array
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'group' => '4-3',
            'count' => $this->items()->count(),
        ];
    }


    public function field4_4(): array
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'group' => '4-4',
            'count' => $this->items()->count(),
        ];
    }


    public function field4_5(): array
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'group' => '4-5',
            'count' => $this->items()->count(),
        ];
    }


    public function field4_6(): array
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'group' => '4-6',
            'count' => $this->items()->count(),
        ];
    }


    public function field4_7(): array
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'group' => '4-7',
            'count' => $this->items()->count(),
        ];
    }


    public function field4_8(): array
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'group' => '4-8',
            'count' => $this->items()->count(),
        ];
    }


    public function field4_9(): array
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'group' => '4-9',
            'count' => $this->items()->count(),
        ];
    }


    public function field4_10(): array
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'group' => '4-10',
            'count' => $this->items()->count(),
        ];
    }


    public function field4_11(): array
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'group' => '4-11',
            'count' => $this->items()->count(),
        ];
    }

}
