<script setup lang="ts">
import { useUser } from './composables/useUser';
const user = useUser();
</script>

<template>
  <main class="app">
    <UserCard :user="user" />
    <RouterLink to="/">Home</RouterLink>
  </main>
</template>
