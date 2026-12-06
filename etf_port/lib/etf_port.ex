defmodule EtfPort do
  @moduledoc """
  Runs a program that speaks the beamports protocol as an Erlang port.

  The protocol is one Erlang term per message, after a 4-byte length
  (`{packet, 4}`), each a map with `"type"`. The program says what it is
  (`hello`: its operations and how many calls it takes at once), then
  that it runs (a `state` whose dimension is `"life"` and state
  `"running"`), and answers each `call` with a `reply` carrying the
  call's id and one of `"ok"` (the data), `"fail"` (a failure the program
  declares: `%{"port" => ..., "details" => ...}`) or `"error"` (a defect,
  or a call it refused). duckport, oxiport and tantiport speak it when
  started with `--etf`.

  Each `EtfPort` process owns one program, which it starts at once. Calls
  wait until the program runs, and beyond the program's concurrency they
  wait their turn. A call whose time is up is cancelled; a program that
  takes one call at a time and doesn't answer within a grace (1 s) after
  that is killed and started again, and the call answers
  `{:error, :uncertain_native_outcome}`: it may or may not have taken
  effect. A program that exits is started again, at most three times in
  ten seconds; after that it is started again once the ten seconds have
  passed, or sooner by `reset/2`. Every state the program
  reports, and its starts and exits, go to `:on_state`.

      {:ok, pid} =
        EtfPort.start_link(
          executable: "/usr/local/bin/duckport",
          args: ["--etf", "--database", "/var/db/app/analytics.duckdb"]
        )

      {:ok, %{"rows" => [%{"answer" => 42}]}} =
        EtfPort.call(pid, "query", %{sql: "SELECT 42 AS answer", params: []})

  Payloads are maps; their keys may be atoms or binaries, and they become
  binaries. Atoms other than `true`, `false` and `nil` become binaries,
  `Date`, `Time`, `NaiveDateTime` and `DateTime` ISO 8601 binaries, and a
  `Decimal` its text. Anything else that the protocol has no term for (a
  tuple, a pid, a function) refuses the call.
  """
  use GenServer

  @max_packet 16 * 1024 * 1024
  @grace 1_000
  @restarts 3
  @restart_window 10_000

  @typedoc """
  Why a call didn't get the program's data.

    * `{:fail, port, details}` - a failure the program declares.
    * a binary - the program's error: a defect, or a call it refused.
    * `:timeout` - the call's time was up before the program took it, or
      the program takes several calls at once and didn't answer in time.
    * `:uncertain_native_outcome` - the program didn't answer in time and
      was killed; the call may or may not have taken effect.
    * `{:native_exit, status}` - the program exited before it answered.
    * `:missing_executable`, `{:spawn_failed, reason}` - the program
      couldn't be started.
    * `{:invalid_payload, message}` - the payload has no term in the
      protocol.
    * `:packet_limit` - the call is larger than 16 MiB.
  """
  @type error ::
          {:fail, String.t(), term()}
          | String.t()
          | :timeout
          | :uncertain_native_outcome
          | {:native_exit, term()}
          | :missing_executable
          | {:spawn_failed, term()}
          | {:invalid_payload, String.t()}
          | :packet_limit

  @doc """
  Starts a process for one program, and the program.

  Options:

    * `:executable` - absolute path of the program (required).
    * `:args` - its arguments, for example `["--etf", "--index", path]`.
    * `:name` - registers the process, as in `GenServer.start_link/3`.
    * `:on_state` - a function given each state as a map
      (`%{"dimension" => "life", "state" => "running"}`): the program's
      own, and `"starting"` when it is started, `"failed"` (with
      `"reason"`) when it exited and isn't started again.
    * `:restart` - `{count, milliseconds}`: how many times an exited
      program is started again within that time (default `{3, 10_000}`).
  """
  @spec start_link(keyword()) :: GenServer.on_start()
  def start_link(opts), do: GenServer.start_link(__MODULE__, opts, name: opts[:name])

  @doc """
  Calls `operation` with `payload` and waits up to `timeout` milliseconds
  for the reply (and the grace after it, for a program that takes one
  call at a time). Returns `{:ok, data}` or `{:error, reason}` (see
  `t:error/0`).
  """
  @spec call(GenServer.server(), String.t(), map(), timeout()) ::
          {:ok, term()} | {:error, error()}
  def call(server, operation, payload \\ %{}, timeout \\ 30_000),
    do: GenServer.call(server, {:call, operation, payload, timeout}, timeout + @grace + 5_000)

  @doc "What the program said it is (its `hello`), once it said it."
  @spec hello(GenServer.server(), timeout()) :: {:ok, map()} | {:error, :not_started}
  def hello(server, timeout \\ 5_000), do: GenServer.call(server, :hello, timeout)

  @doc """
  Stops the program once the calls made before have been answered, and
  starts it again. A barrier: nothing called before it is still running
  in the program afterwards.
  """
  @spec reset(GenServer.server(), timeout()) :: :ok
  def reset(server, timeout \\ 30_000), do: GenServer.call(server, :reset, timeout)

  # --- the process ---------------------------------------------------------

  @impl true
  def init(opts) do
    Process.flag(:trap_exit, true)
    {count, window} = opts[:restart] || {@restarts, @restart_window}

    state = %{
      executable: opts[:executable],
      args: opts[:args] || [],
      on_state: opts[:on_state] || fn _ -> :ok end,
      restarts: count,
      window: window,
      port: nil,
      life: :down,
      reason: nil,
      hello: nil,
      concurrency: 1,
      next_id: 1,
      in_flight: %{},
      queue: :queue.new(),
      starts: []
    }

    {:ok, start_program(state)}
  end

  @impl true
  def handle_call({:call, operation, payload, timeout}, from, state) do
    with {:ok, payload} <- normalize_payload(payload),
         message = %{
           "type" => "call",
           "operation" => to_string(operation),
           "payload" => payload
         },
         :ok <- within_limit(message) do
      ref = make_ref()
      timer = Process.send_after(self(), {:expire, ref}, timeout)
      item = {:call, ref, from, message, timer}

      case state.life do
        :down ->
          with true <- may_start?(state),
               %{life: :starting} = state <- start_program(state) do
            {:noreply, enqueue(state, item)}
          else
            %{} = state ->
              Process.cancel_timer(timer)
              {:reply, {:error, state.reason}, state}

            false ->
              Process.cancel_timer(timer)
              {:reply, {:error, state.reason}, state}
          end

        _ ->
          {:noreply, state |> enqueue(item) |> dispatch()}
      end
    else
      {:error, reason} -> {:reply, {:error, reason}, state}
    end
  end

  def handle_call(:hello, _from, %{hello: nil} = state),
    do: {:reply, {:error, :not_started}, state}

  def handle_call(:hello, _from, state), do: {:reply, {:ok, state.hello}, state}

  def handle_call(:reset, from, state) do
    case state.life do
      :down -> {:reply, :ok, start_program(state)}
      _ -> {:noreply, state |> enqueue({:reset, from}) |> dispatch()}
    end
  end

  @impl true
  def handle_info({port, {:data, bytes}}, %{port: port} = state) do
    case decode(bytes) do
      {:ok, message} -> {:noreply, message(message, state)}
      :error -> {:noreply, exited({:invalid_protocol, :undecodable}, kill(state))}
    end
  end

  def handle_info({port, {:exit_status, status}}, %{port: port} = state),
    do: {:noreply, exited({:native_exit, status}, %{state | port: nil})}

  def handle_info({:EXIT, port, reason}, %{port: port} = state),
    do: {:noreply, exited({:native_exit, reason}, %{state | port: nil})}

  def handle_info({:expire, ref}, state) do
    case take_queued(state, ref) do
      {:ok, {:call, _, from, _, _}, state} ->
        GenServer.reply(from, {:error, :timeout})
        {:noreply, state}

      :error ->
        {:noreply, expire_in_flight(state, ref)}
    end
  end

  def handle_info({:grace, id}, state) do
    case state.in_flight do
      %{^id => %{from: from}} ->
        GenServer.reply(from, {:error, :uncertain_native_outcome})
        state = %{state | in_flight: Map.delete(state.in_flight, id)}
        {:noreply, state |> kill() |> abandon(:uncertain_native_outcome) |> start_program()}

      _ ->
        {:noreply, state}
    end
  end

  def handle_info(:retry, %{life: :down} = state) do
    if may_start?(state),
      do: {:noreply, start_program(state)},
      else: {:noreply, state}
  end

  def handle_info(_message, state), do: {:noreply, state}

  @impl true
  def terminate(_reason, state), do: kill(state)

  # --- the program's messages ------------------------------------------------

  defp message(%{"type" => "hello"} = hello, state) do
    case hello do
      %{"protocol" => 2} ->
        concurrency =
          case hello["concurrency"] do
            n when is_integer(n) and n > 0 -> n
            _ -> 1
          end

        %{state | hello: hello, concurrency: concurrency}

      _ ->
        exited({:incompatible_protocol, hello["protocol"]}, kill(state))
    end
  end

  defp message(%{"type" => "state"} = report, state) do
    report_state(state, Map.delete(report, "type"))

    case report do
      %{"dimension" => "life", "state" => "running"} ->
        dispatch(%{state | life: :running})

      _ ->
        state
    end
  end

  defp message(%{"type" => "reply", "id" => id} = reply, state) do
    case Map.pop(state.in_flight, id) do
      {nil, _} ->
        # The reply to a call already answered :timeout.
        state

      {call, in_flight} ->
        Process.cancel_timer(call.timer)
        if call[:grace], do: Process.cancel_timer(call.grace)
        GenServer.reply(call.from, outcome(reply))
        dispatch(%{state | in_flight: in_flight})
    end
  end

  defp message(_other, state), do: state

  defp outcome(%{"ok" => data}), do: {:ok, data}

  defp outcome(%{"fail" => %{"port" => port} = fail}),
    do: {:error, {:fail, port, Map.get(fail, "details")}}

  defp outcome(%{"error" => message}), do: {:error, message}
  defp outcome(_reply), do: {:error, :invalid_protocol}

  # --- calls -----------------------------------------------------------------

  defp enqueue(state, item), do: %{state | queue: :queue.in(item, state.queue)}

  # Calls go to a running program up to its concurrency; a reset waits
  # until nothing is in flight.
  defp dispatch(%{life: :running} = state) do
    case :queue.out(state.queue) do
      {{:value, {:reset, from}}, queue} when map_size(state.in_flight) == 0 ->
        GenServer.reply(from, :ok)
        %{state | queue: queue} |> kill() |> start_program()

      {{:value, {:call, ref, from, message, timer}}, queue}
      when map_size(state.in_flight) < state.concurrency ->
        id = state.next_id
        # Should the program have just exited, its exit answers the call.
        send_message(state, Map.put(message, "id", id))
        call = %{ref: ref, from: from, timer: timer}

        dispatch(%{
          state
          | queue: queue,
            next_id: id + 1,
            in_flight: Map.put(state.in_flight, id, call)
        })

      _ ->
        state
    end
  end

  defp dispatch(state), do: state

  defp take_queued(state, ref) do
    {match, rest} =
      state.queue
      |> :queue.to_list()
      |> Enum.split_with(&match?({:call, ^ref, _, _, _}, &1))

    case match do
      [item] -> {:ok, item, %{state | queue: :queue.from_list(rest)}}
      [] -> :error
    end
  end

  # A call in flight whose time is up is cancelled. A program that takes
  # one call at a time has a grace to answer; one that takes several
  # answers this call :timeout now.
  defp expire_in_flight(state, ref) do
    case Enum.find(state.in_flight, fn {_id, call} -> call.ref == ref end) do
      nil ->
        state

      {id, call} ->
        send_message(state, %{"type" => "cancel", "id" => id})

        if state.concurrency == 1 do
          grace = Process.send_after(self(), {:grace, id}, @grace)
          put_in(state.in_flight[id], Map.put(call, :grace, grace))
        else
          GenServer.reply(call.from, {:error, :timeout})
          %{state | in_flight: Map.delete(state.in_flight, id)}
        end
    end
  end

  # The calls in flight when the program stopped: they answer `reason`.
  defp abandon(state, reason) do
    Enum.each(state.in_flight, fn {_id, call} ->
      Process.cancel_timer(call.timer)
      if call[:grace], do: Process.cancel_timer(call.grace)
      GenServer.reply(call.from, {:error, reason})
    end)

    %{state | in_flight: %{}}
  end

  # --- the program -------------------------------------------------------------

  defp start_program(state) do
    executable = state.executable
    state = %{state | hello: nil, concurrency: 1, starts: [now() | state.starts]}

    if is_binary(executable) and File.regular?(executable) do
      try do
        port =
          Port.open({:spawn_executable, executable}, [
            :binary,
            :exit_status,
            :use_stdio,
            :hide,
            {:packet, 4},
            args: state.args
          ])

        report_state(state, %{"dimension" => "life", "state" => "starting"})
        %{state | port: port, life: :starting, reason: nil}
      rescue
        e -> down(state, {:spawn_failed, Exception.message(e)})
      end
    else
      down(state, :missing_executable)
    end
  end

  # The program is gone: the calls in flight answer why, and it is started
  # again within the budget; otherwise the queued calls answer why too.
  defp exited(reason, state) do
    state = abandon(%{state | port: nil}, reason)

    if may_start?(state) do
      start_program(state)
    else
      down(state, reason)
    end
  end

  defp down(state, reason) do
    report_state(state, %{"dimension" => "life", "state" => "failed", "reason" => inspect(reason)})

    Enum.each(:queue.to_list(state.queue), fn
      {:call, _ref, from, _message, timer} ->
        Process.cancel_timer(timer)
        GenServer.reply(from, {:error, reason})

      {:reset, from} ->
        GenServer.reply(from, :ok)
    end)

    # Started again once the window allows, whether or not anyone calls.
    Process.send_after(self(), :retry, state.window)
    %{state | port: nil, life: :down, reason: reason, queue: :queue.new()}
  end

  defp may_start?(state) do
    since = now() - state.window
    Enum.count(state.starts, &(&1 > since)) <= state.restarts
  end

  defp now, do: System.monotonic_time(:millisecond)

  defp send_message(%{port: nil}, _message), do: :ok

  defp send_message(%{port: port}, message) do
    Port.command(port, :erlang.term_to_binary(message))
    :ok
  rescue
    ArgumentError -> :ok
  end

  defp report_state(state, report) do
    state.on_state.(report)
  rescue
    _ -> :ok
  end

  defp decode(bytes) do
    case :erlang.binary_to_term(bytes, [:safe]) do
      %{"type" => type} = message when is_binary(type) -> {:ok, message}
      _ -> :error
    end
  rescue
    ArgumentError -> :error
  end

  # Kill the program's process itself before anything else runs: a late
  # write must never overlap what comes next.
  defp kill(%{port: nil} = state), do: state

  defp kill(%{port: port} = state) do
    case Port.info(port, :os_pid) do
      {:os_pid, pid} ->
        if match?({:win32, _}, :os.type()) do
          System.cmd("taskkill", ["/PID", to_string(pid), "/T", "/F"], stderr_to_stdout: true)
        else
          System.cmd("kill", ["-KILL", to_string(pid)], stderr_to_stdout: true)
        end

        await_exit(pid, now() + 5_000)

      _ ->
        :ok
    end

    if Port.info(port), do: Port.close(port)
    %{state | port: nil}
  end

  defp await_exit(pid, deadline) do
    alive =
      if match?({:win32, _}, :os.type()) do
        {output, _} =
          System.cmd("tasklist", ["/FI", "PID eq #{pid}", "/FO", "CSV", "/NH"],
            stderr_to_stdout: true
          )

        String.contains?(output, "\",\"#{pid}\",")
      else
        {_, code} = System.cmd("kill", ["-0", to_string(pid)], stderr_to_stdout: true)
        code == 0
      end

    if alive and now() < deadline do
      Process.sleep(25)
      await_exit(pid, deadline)
    end
  end

  # --- payloads ----------------------------------------------------------------

  defp within_limit(message) do
    if byte_size(:erlang.term_to_binary(message)) > @max_packet,
      do: {:error, :packet_limit},
      else: :ok
  end

  defp normalize_payload(payload) when is_map(payload) and not is_struct(payload) do
    {:ok, normalize(payload)}
  rescue
    e in ArgumentError -> {:error, {:invalid_payload, Exception.message(e)}}
  end

  defp normalize_payload(payload),
    do: {:error, {:invalid_payload, "a payload is a map, not #{inspect(payload)}"}}

  @doc false
  # The term the protocol carries for a value (public for the tests).
  def normalize(value) when is_binary(value) or is_number(value), do: value
  def normalize(value) when value in [true, false, nil], do: value
  def normalize(value) when is_atom(value), do: Atom.to_string(value)
  def normalize(%Date{} = value), do: Date.to_iso8601(value)
  def normalize(%Time{} = value), do: Time.to_iso8601(value)
  def normalize(%NaiveDateTime{} = value), do: NaiveDateTime.to_iso8601(value)
  def normalize(%DateTime{} = value), do: DateTime.to_iso8601(value)
  # Decimal isn't a dependency: its to_string/1, called by name.
  def normalize(%{__struct__: Decimal} = value), do: apply(Decimal, :to_string, [value])

  def normalize(value) when is_map(value) and not is_struct(value),
    do: Map.new(value, fn {k, v} -> {key(k), normalize(v)} end)

  def normalize(value) when is_list(value) do
    if List.improper?(value),
      do: raise(ArgumentError, "an improper list has no term in the protocol"),
      else: Enum.map(value, &normalize/1)
  end

  def normalize(value),
    do: raise(ArgumentError, "#{inspect(value)} has no term in the protocol")

  defp key(k) when is_binary(k), do: k
  defp key(k) when is_atom(k) and k not in [true, false, nil], do: Atom.to_string(k)

  defp key(k),
    do: raise(ArgumentError, "a map key is a binary or an atom, not #{inspect(k)}")
end
