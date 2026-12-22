defmodule MyApp.App do
  alias MyApp.Accounts
  alias MyApp.Controllers.{UserController, PostController}
  import MyApp.Helpers, only: [format_date: 1]
  use GenServer
  require Logger

  defstruct [:name, :age]

  @type user :: map()
  @typep internal :: term()
  @opaque secret :: term()
  @callback on_event(term()) :: :ok

  def hello(name) do
    name
  end

  defp validate_name(name) do
    name != ""
  end

  defmacro my_macro(arg) do
    arg
  end

  defmacrop my_macrop(arg) do
    arg
  end

  defguard is_even(value) when rem(value, 2) == 0

  defguardp is_private_guard(value) when value > 0

  defdelegate fetch(id), to: Accounts

  defmodule Inner do
    def inner_fn do
      :ok
    end
  end
end

defprotocol MyApp.Describable do
  @fallback_to_any true
  def describe(data)
end

defimpl MyApp.Describable, for: Integer do
  def describe(int), do: "Integer: #{int}"
end
