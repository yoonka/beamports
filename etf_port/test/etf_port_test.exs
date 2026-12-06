defmodule EtfPortTest do
  use ExUnit.Case, async: true
  import Bitwise

  # A program that speaks the protocol, in Node.js, which reads its stdio
  # as bytes on every platform.
  @fake Path.expand("support/fake_program.js", __DIR__)

  defp fake(args, opts \\ []) do
    node = System.find_executable("node") || flunk("node isn't on PATH")
    test = self()

    start_supervised!(
      {EtfPort,
       Keyword.merge(
         [
           executable: node,
           args: [@fake | args],
           on_state: fn state -> send(test, {:state, state}) end
         ],
         opts
       )},
      id: make_ref()
    )
  end

  defp running do
    assert_receive {:state, %{"dimension" => "life", "state" => "running"}}, 10_000
  end

  test "a call gets its data, and the payload becomes terms of the protocol" do
    port = fake(["1"])

    assert {:ok, data} =
             EtfPort.call(port, "echo", %{
               text: "é",
               list: [1, 2.5, nil, true, :atom],
               day: ~D[2024-02-29],
               at: ~U[2024-01-01 00:00:00Z],
               nested: %{"big" => 1 <<< 100, bytes: <<255, 0>>}
             })

    assert data == %{
             "text" => "é",
             "list" => [1, 2.5, nil, true, "atom"],
             "day" => "2024-02-29",
             "at" => "2024-01-01T00:00:00Z",
             "nested" => %{"big" => 1 <<< 100, "bytes" => <<255, 0>>}
           }
  end

  test "every byte passes unchanged, and ids past the small ones" do
    port = fake(["1"])
    bytes = :binary.list_to_bin(Enum.to_list(0..255))

    for n <- 1..300 do
      assert {:ok, %{"bytes" => ^bytes, "n" => ^n}} =
               EtfPort.call(port, "echo", %{bytes: bytes, n: n})
    end
  end

  test "a declared failure, an error, and what the program says it is" do
    port = fake(["1"])
    assert {:error, {:fail, "not_found", %{"why" => "asked"}}} = EtfPort.call(port, "fail")
    assert {:error, "boom"} = EtfPort.call(port, "error")
    assert {:ok, %{"program" => "fake", "concurrency" => 1}} = EtfPort.hello(port)
  end

  test "a payload the protocol has no term for refuses the call" do
    port = fake(["1"])
    assert {:error, {:invalid_payload, _}} = EtfPort.call(port, "echo", %{t: {1, 2}})
    assert {:error, {:invalid_payload, _}} = EtfPort.call(port, "echo", [1])
    assert {:ok, %{}} = EtfPort.call(port, "echo")
  end

  test "calls wait until the program runs" do
    port = fake(["1", "noready"])
    assert {:error, :timeout} = EtfPort.call(port, "echo", %{}, 300)
  end

  test "a program of concurrency 1 that doesn't answer in time is killed and started again" do
    port = fake(["1"])
    running()
    started = System.monotonic_time(:millisecond)
    assert {:error, :uncertain_native_outcome} = EtfPort.call(port, "sleep", %{ms: 10_000}, 200)
    assert System.monotonic_time(:millisecond) - started < 3_000
    running()
    assert {:ok, %{"ms" => 1}} = EtfPort.call(port, "sleep", %{ms: 1})
  end

  test "calls overlap up to the program's concurrency" do
    port = fake(["2"])
    running()
    started = System.monotonic_time(:millisecond)

    results =
      for _ <- 1..2,
          do: Task.async(fn -> EtfPort.call(port, "sleep", %{ms: 400}) end)

    assert [{:ok, _}, {:ok, _}] = Task.await_many(results, 5_000)
    assert System.monotonic_time(:millisecond) - started < 750
    # A late call of a program that takes several answers :timeout, and the
    # program keeps running.
    assert {:error, :timeout} = EtfPort.call(port, "sleep", %{ms: 2_000}, 100)
    assert {:ok, _} = EtfPort.call(port, "echo")
  end

  test "a program that exits is started again, within a budget" do
    port = fake(["1"], restart: {1, 60_000})
    running()
    assert {:error, {:native_exit, 3}} = EtfPort.call(port, "exit", %{status: 3})
    running()
    assert {:ok, _} = EtfPort.call(port, "echo")
    assert {:error, {:native_exit, 4}} = EtfPort.call(port, "exit", %{status: 4})
    assert_receive {:state, %{"state" => "failed", "reason" => "{:native_exit, 4}"}}, 5_000
    assert {:error, {:native_exit, 4}} = EtfPort.call(port, "echo")
    # A reset starts it again whatever the budget.
    assert :ok = EtfPort.reset(port)
    running()
    assert {:ok, _} = EtfPort.call(port, "echo")
  end

  test "a program whose budget is spent is started again once the window has passed" do
    port = fake(["1"], restart: {0, 3_000})
    running()
    assert {:error, {:native_exit, 3}} = EtfPort.call(port, "exit", %{status: 3})
    assert_receive {:state, %{"state" => "failed"}}, 5_000
    running()
    assert {:ok, _} = EtfPort.call(port, "echo")
  end

  test "a reset waits for the calls made before it" do
    port = fake(["1"])
    running()
    slow = Task.async(fn -> EtfPort.call(port, "sleep", %{ms: 300}) end)
    Process.sleep(50)
    assert :ok = EtfPort.reset(port)
    assert {:ok, %{"ms" => 300}} = Task.await(slow)
    running()
    assert {:ok, _} = EtfPort.call(port, "echo")
  end

  test "a program of another protocol isn't used" do
    port = fake(["1", "badhello"], restart: {0, 60_000})
    assert {:error, {:incompatible_protocol, 1}} = EtfPort.call(port, "echo")
  end

  test "a missing executable" do
    port = start_supervised!({EtfPort, executable: "/nonexistent/program"})
    assert {:error, :missing_executable} = EtfPort.call(port, "echo")
  end

  describe "the programs" do
    defp program(variable, args) do
      dir = Path.join(System.tmp_dir!(), "etf-port-#{System.unique_integer([:positive])}")
      File.mkdir_p!(dir)
      on_exit(fn -> File.rm_rf!(dir) end)
      test = self()

      port =
        start_supervised!(
          {EtfPort,
           executable: System.fetch_env!(variable),
           args: args.(dir),
           on_state: fn state -> send(test, {:state, state}) end},
          id: make_ref()
        )

      running()
      port
    end

    @tag :duckport
    test "duckport keeps integers and bytes" do
      port = program("ETF_PORT_DUCKPORT", &["--etf", "--database", Path.join(&1, "t.duckdb")])

      assert {:ok, %{"committed" => true}} =
               EtfPort.call(port, "batch", %{
                 statements: [
                   %{sql: "CREATE TABLE t (n HUGEINT, b BLOB, d DATE)", params: []},
                   %{
                     sql: "INSERT INTO t VALUES (?, ?, ?)",
                     params: [1 <<< 100, <<255>>, ~D[2024-02-29]]
                   }
                 ]
               })

      assert {:ok, %{"rows" => [%{"n" => n, "b" => <<255>>, "d" => "2024-02-29"}]}} =
               EtfPort.call(port, "query", %{sql: "SELECT * FROM t", params: []})

      assert n == 1 <<< 100

      assert {:error, {:fail, "query_failed", %{"message" => _}}} =
               EtfPort.call(port, "query", %{sql: "SELEKT", params: []})
    end

    @tag :oxiport
    test "oxiport keeps literals' datatypes" do
      port = program("ETF_PORT_OXIPORT", &["--etf", "--location", Path.join(&1, "store")])

      assert {:ok, %{"committed" => true}} =
               EtfPort.call(port, "update", %{
                 sparql:
                   ~s(INSERT DATA { <http://e/s> <http://e/p> "4"^^<http://www.w3.org/2001/XMLSchema#integer> })
               })

      assert {:ok, %{"results" => %{"bindings" => [%{"o" => o}]}}} =
               EtfPort.call(port, "query", %{sparql: "SELECT ?o WHERE { ?s ?p ?o }"})

      assert o["datatype"] == "http://www.w3.org/2001/XMLSchema#integer"
    end

    @tag :tantiport
    test "tantiport returns the metadata it was given" do
      port = program("ETF_PORT_TANTIPORT", &["--etf", "--index", Path.join(&1, "index")])
      metadata = %{"n" => 1 <<< 70, "f" => 0.5, "bytes" => <<255, 254>>, "none" => nil}

      assert {:ok, %{"committed" => true}} =
               EtfPort.call(port, "upsert", %{
                 id: "a",
                 hierarchy: "h",
                 title: "Quasar",
                 text: "a quasar",
                 metadata: metadata
               })

      assert {:ok, %{"results" => [result]}} = EtfPort.call(port, "search", %{query: "quasar"})
      assert result == Map.put(metadata, "id", "a")
    end
  end
end
