@extends('layouts.app')
@section('content')
    @include('partials.header')
    <x-alert title="Welcome" />
    @component('components.banner')@endcomponent
    <p>Total: {{ format_money($total) }} ({{ count($items) }})</p>
@endsection
