<?php

namespace App\Models\General;

use Illuminate\Database\Eloquent\Model;

class CatalogModel3 extends Model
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

    public function field3_0(): array
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'group' => '3-0',
            'count' => $this->items()->count(),
        ];
    }


    public function field3_1(): array
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'group' => '3-1',
            'count' => $this->items()->count(),
        ];
    }


    public function field3_2(): array
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'group' => '3-2',
            'count' => $this->items()->count(),
        ];
    }


    public function field3_3(): array
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'group' => '3-3',
            'count' => $this->items()->count(),
        ];
    }


    public function field3_4(): array
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'group' => '3-4',
            'count' => $this->items()->count(),
        ];
    }


    public function field3_5(): array
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'group' => '3-5',
            'count' => $this->items()->count(),
        ];
    }


    public function field3_6(): array
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'group' => '3-6',
            'count' => $this->items()->count(),
        ];
    }


    public function field3_7(): array
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'group' => '3-7',
            'count' => $this->items()->count(),
        ];
    }


    public function field3_8(): array
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'group' => '3-8',
            'count' => $this->items()->count(),
        ];
    }


    public function field3_9(): array
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'group' => '3-9',
            'count' => $this->items()->count(),
        ];
    }


    public function field3_10(): array
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'group' => '3-10',
            'count' => $this->items()->count(),
        ];
    }


    public function field3_11(): array
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'group' => '3-11',
            'count' => $this->items()->count(),
        ];
    }

}
