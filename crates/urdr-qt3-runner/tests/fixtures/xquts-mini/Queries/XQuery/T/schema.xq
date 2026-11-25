import schema namespace b = "urn:b";

declare variable $input-context external;

(data($input-context/b:n) + 1) instance of xs:integer
