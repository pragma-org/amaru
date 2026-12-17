(program 1.1.0
  [ (lam deep
      [ [ (builtin equalsData) (con data (I 1)) ] deep ])
    [ (lam build [ [ [ build build ] (con integer 2000) ] (con data (I 7)) ])
      (lam self (lam n (lam acc
        (force
          [ [ [ (force (builtin ifThenElse)) [ [ (builtin equalsInteger) n ] (con integer 0) ] ]
              (delay acc) ]
            (delay
              [ [ [ self self ] [ [ (builtin subtractInteger) n ] (con integer 1) ] ]
                [ (builtin listData) [ [ (force (builtin mkCons)) acc ] [ (builtin mkNilData) (con unit ()) ] ] ] ]) ])))) ] ]
)
