#!/usr/bin/env escript
%%! -noinput
%% A program that speaks the beamports protocol, for EtfPort's tests:
%% escript fake_program.erl <concurrency> [normal | noready | badhello]
%%
%% echo answers its payload; sleep waits payload ms first; fail declares
%% a failure; error refuses; exit halts with payload status.
-module(fake_program).
-mode(compile).
-export([main/1]).

main(Args) ->
    Concurrency = case Args of [C | _] -> list_to_integer(C); [] -> 1 end,
    Mode = case Args of [_, M | _] -> M; _ -> "normal" end,
    Port = open_port({fd, 0, 1}, [{packet, 4}, binary, eof]),
    Protocol = case Mode of "badhello" -> 1; _ -> 2 end,
    send(Port, #{<<"type">> => <<"hello">>, <<"protocol">> => Protocol,
                 <<"program">> => <<"fake">>, <<"version">> => <<"2.0.0">>,
                 <<"operations">> => [<<"echo">>, <<"sleep">>, <<"fail">>,
                                      <<"error">>, <<"exit">>],
                 <<"concurrency">> => Concurrency}),
    case Mode of
        "noready" -> ok;
        _ -> send(Port, #{<<"type">> => <<"state">>, <<"dimension">> => <<"life">>,
                          <<"state">> => <<"running">>})
    end,
    loop(Port).

send(Port, Term) -> port_command(Port, term_to_binary(Term)).

loop(Port) ->
    receive
        {Port, {data, Bin}} ->
            case binary_to_term(Bin, [safe]) of
                #{<<"type">> := <<"call">>, <<"id">> := Id, <<"operation">> := Op,
                  <<"payload">> := Payload} ->
                    spawn(fun() -> answer(Port, Id, Op, Payload) end);
                _ ->
                    ok
            end,
            loop(Port);
        {Port, eof} ->
            halt(0)
    end.

reply(Port, Id, Key, Value) ->
    send(Port, #{<<"type">> => <<"reply">>, <<"id">> => Id, Key => Value}).

answer(Port, Id, <<"echo">>, P) -> reply(Port, Id, <<"ok">>, P);
answer(Port, Id, <<"sleep">>, #{<<"ms">> := Ms} = P) ->
    timer:sleep(Ms),
    reply(Port, Id, <<"ok">>, P);
answer(Port, Id, <<"fail">>, _) ->
    reply(Port, Id, <<"fail">>, #{<<"port">> => <<"not_found">>,
                                  <<"details">> => #{<<"why">> => <<"asked">>}});
answer(Port, Id, <<"error">>, _) -> reply(Port, Id, <<"error">>, <<"boom">>);
answer(_Port, _Id, <<"exit">>, P) -> halt(maps:get(<<"status">>, P, 3));
answer(Port, Id, _, _) -> reply(Port, Id, <<"error">>, <<"unknown_operation">>).
