import { createSlice } from '@reduxjs/toolkit';

export const todosSlice = createSlice({
  name: 'todos',
  initialState: { items: [], filter: 'all' },
  reducers: {
    addTodo(state, action) {
      state.items = [action.payload, ...state.items];
    },
    clearTodos(state) {
      state.items = [];
    },
  },
});

export function dispatchSomething(dispatch: any) {
  dispatch(todosSlice.actions.addTodo());
}
