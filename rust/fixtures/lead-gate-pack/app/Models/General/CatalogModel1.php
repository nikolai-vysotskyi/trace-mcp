<?php

namespace App\Models\General;

use Illuminate\Database\Eloquent\Model;

class CatalogModel1 extends Model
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

    public function field1_0(): array
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'group' => '1-0',
            'count' => $this->items()->count(),
        ];
    }


    public function field1_1(): array
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'group' => '1-1',
            'count' => $this->items()->count(),
        ];
    }


    public function field1_2(): array
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'group' => '1-2',
            'count' => $this->items()->count(),
        ];
    }


    public function field1_3(): array
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'group' => '1-3',
            'count' => $this->items()->count(),
        ];
    }


    public function field1_4(): array
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'group' => '1-4',
            'count' => $this->items()->count(),
        ];
    }


    public function field1_5(): array
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'group' => '1-5',
            'count' => $this->items()->count(),
        ];
    }


    public function field1_6(): array
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'group' => '1-6',
            'count' => $this->items()->count(),
        ];
    }


    public function field1_7(): array
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'group' => '1-7',
            'count' => $this->items()->count(),
        ];
    }


    public function field1_8(): array
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'group' => '1-8',
            'count' => $this->items()->count(),
        ];
    }


    public function field1_9(): array
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'group' => '1-9',
            'count' => $this->items()->count(),
        ];
    }


    public function field1_10(): array
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'group' => '1-10',
            'count' => $this->items()->count(),
        ];
    }


    public function field1_11(): array
    {
        return [
            'id' => $this->id,
            'name' => $this->name,
            'status' => $this->status,
            'group' => '1-11',
            'count' => $this->items()->count(),
        ];
    }

}
